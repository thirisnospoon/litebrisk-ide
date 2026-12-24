//! Django, FastAPI and Flask support in the editor:
//! - Ctrl+B / Ctrl+Click on a template name (`render(request, "polls/detail.html")`,
//!   `{% extends "base.html" %}`), a URL name (`reverse("polls:detail")`, `{% url %}`,
//!   `url_for()`), a URLconf in `include("polls.urls")` or a static file opens it;
//! - Go to Related Symbol (Ctrl+Alt+Home): from a template to the views that render it and
//!   the templates that extend or include it; from a view to its templates;
//! - the Endpoints tool window: every route of the project with its methods and view;
//! - an endpoint icon next to each route handler, whose menu finds the requests that reach
//!   it (`.http` files, test clients) or writes one;
//! - Ctrl+B on a request (an `.http` request line, `client.get("/items/1")`) opens the
//!   handler it reaches.
//!
//! The index (`web::Index`) is built in the background on first use and rebuilt
//! after a Python file or a template is saved.

use super::lsp_ui::NavPos;
use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, EventEmitter, FocusHandle, Focusable as _, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use web::{Index, Loc, Ref};

/// After `{%`: adds ` %}`, or completes the `}` the editor paired with the `{`. False when
/// the caret is not right after an unclosed `{%`.
fn close_tag(e: &mut Editor, cx: &mut Context<Editor>) -> bool {
    let caret = e.buffer.primary().head;
    if caret < 2 || e.buffer.selections.len() > 1 {
        return false;
    }
    let rope = e.buffer.rope();
    if rope.slice(caret - 2..caret) != "{%" {
        return false;
    }
    let (line, col) = e.caret_line_col();
    let rest: String = e.buffer.line(line).chars().skip(col).collect();
    let paired = rest.starts_with('}');
    // Text follows: the tag is typed around something that has its own end.
    if !paired && !rest.trim().is_empty() {
        return false;
    }
    e.buffer.replace_ranges(vec![(caret..caret, if paired { " %" } else { " %}" }.to_string())]);
    e.buffer.set_caret(caret, false);
    cx.notify();
    true
}

#[derive(Default)]
pub struct WebState {
    pub index: Option<Arc<Index>>,
    /// A file that can change routes or templates was saved since the scan.
    pub stale: bool,
    pub scanning: bool,
    /// Callbacks waiting for the scan in progress.
    waiting: Vec<WebCallback>,
}

/// A callback that runs with a current index.
type WebCallback = Box<dyn FnOnce(&mut Workspace, &Index, &mut Window, &mut Context<Workspace>)>;

impl Workspace {
    /// Runs `f` with a current index: at once when there is one, otherwise after a
    /// background scan.
    fn with_web(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &Index, &mut Window, &mut Context<Self>) + 'static) {
        if let (Some(idx), false) = (self.web.index.clone(), self.web.stale) {
            return f(self, &idx, window, cx);
        }
        self.web.waiting.push(Box::new(f));
        self.scan_web(Some(window), cx);
    }

    /// Rescans the project (once at a time); callbacks waiting for it run when it ends.
    pub(super) fn scan_web(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.scan_web_from(None, window, cx);
    }

    /// [`Workspace::scan_web`] over `files` when given: the startup scan reads the file list
    /// just built instead of walking the project a second time. Later rescans walk the disk,
    /// which also sees files created in folders the disk poll does not watch.
    pub(super) fn scan_web_from(&mut self, files: Option<Arc<project::FileList>>, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.web.scanning {
            // A scan without a window (the startup one) does not run the waiting callbacks:
            // when it ends, scan again for them.
            if let Some(window) = window {
                let bg = cx.background_executor().clone();
                cx.spawn_in(window, async move |this, cx| {
                    while this.update(cx, |this, _| this.web.scanning).unwrap_or(false) {
                        bg.timer(std::time::Duration::from_millis(50)).await;
                    }
                    let _ = this.update_in(cx, |this, window, cx| {
                        if !this.web.waiting.is_empty() {
                            this.scan_web(Some(window), cx);
                        }
                    });
                })
                .detach();
            }
            return;
        }
        self.web.scanning = true;
        // A list built earlier does not show changes made since; whoever marked the index
        // stale gets a scan of the disk.
        if files.is_none() {
            self.web.stale = false;
        }
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            match files {
                Some(list) => Index::scan_files(&list),
                None => Index::scan(&root),
            }
        });
        let finish = |this: &mut Self, idx: Index, cx: &mut Context<Self>| -> Arc<Index> {
            let idx = Arc::new(idx);
            let first = this.web.index.as_ref().is_none_or(|i| i.django.is_empty());
            this.web.index = Some(idx.clone());
            this.web.scanning = false;
            this.endpoints.index_changed(&idx, cx);
            let eds: Vec<_> = this.editors().cloned().collect();
            for ed in eds {
                this.push_route_lines(&ed, cx);
            }
            // The names in queries are checked against the models just read.
            if !idx.django.is_empty() {
                this.own_check_all(cx);
                // Without Django's stubs the models also say what of ty's findings is no mistake.
                let checker = this.checker(cx);
                let news = cx.background_executor().spawn(async move { checker.look_for_stubs() });
                cx.spawn(async move |this, cx| {
                    if news.await || first {
                        let _ = this.update(cx, |this, cx| this.relint_all(cx));
                    }
                })
                .detach();
            }
            idx
        };
        if let Some(window) = window {
            cx.spawn_in(window, async move |this, cx| {
                let idx = task.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let idx = finish(this, idx, cx);
                    for f in std::mem::take(&mut this.web.waiting) {
                        f(this, &idx, window, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            cx.spawn(async move |this, cx| {
                let idx = task.await;
                let _ = this.update(cx, |this, cx| {
                    finish(this, idx, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Saved files: Python files and templates can change routes and template folders.
    pub(super) fn web_files_saved(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let relevant = paths.iter().any(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            matches!(ext.as_str(), "py" | "html" | "htm" | "jinja" | "jinja2" | "j2" | "txt")
        });
        if relevant && self.web.index.is_some() {
            self.web.stale = true;
            // The endpoint icons follow the routes; a project without routes waits until
            // someone asks.
            if self.bottom == Some(BottomTool::Endpoints) || self.web.index.as_ref().is_some_and(|i| !i.routes.is_empty() || !i.django.is_empty()) {
                self.scan_web(None, cx);
            }
        }
    }

    /// Search Everywhere: routes whose path matches a query with a `/` in it (`/items`,
    /// `/items/42`, `post /items`), opening their handler.
    pub(super) fn endpoint_items(&self, q: &str, limit: usize) -> Vec<super::PopupItem> {
        let Some(idx) = self.web.index.as_ref().filter(|_| q.contains('/')) else { return Vec::new() };
        web::search(&idx.routes, q)
            .into_iter()
            .take(limit)
            .map(|r| {
                let l = r.handler_at.clone().unwrap_or_else(|| r.at.clone());
                let rel = l.path.strip_prefix(&self.root).unwrap_or(&l.path).to_string_lossy().replace('\\', "/");
                let name = r.name.clone().unwrap_or_else(|| r.handler.clone());
                super::PopupItem {
                    label: route_label(r),
                    detail: format!("{} · {name} · {rel}:{}", r.framework.name(), l.line + 1),
                    hint: String::new(),
                    target: super::Target::Symbol(l.path, l.line, l.col, syntax::OutlineKind::Function),
                }
            })
            .collect()
    }

    /// The editor's endpoint icons: the lines of the route handlers in its file.
    pub(super) fn push_route_lines(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        let lines: Vec<usize> = self.web.index.as_ref().map(|i| i.route_lines(&path).into_keys().collect()).unwrap_or_default();
        ed.update(cx, |e, cx| {
            if e.set_route_lines(lines) {
                cx.notify();
            }
        });
    }

    /// A click on the endpoint icon of `line`: the routes there, each with Find Requests,
    /// Generate HTTP Request and Show in Endpoints.
    pub(super) fn route_mark_menu(&mut self, ed: Entity<Editor>, line: usize, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        use super::menu_ui::Entry;
        use std::rc::Rc;
        let Some(path) = ed.read(cx).path.clone() else { return };
        let Some(idx) = self.web.index.clone() else { return };
        let routes: Vec<web::Route> = idx.routes_at(&path, line).into_iter().cloned().collect();
        let mut entries = Vec::new();
        for r in routes {
            let label = route_label(&r);
            let mut sub = Vec::new();
            let find = r.clone();
            sub.push(Entry::Item {
                label: tr("Find Requests").into(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| this.find_requests(find.clone(), window, cx)),
            });
            let methods = if r.methods.is_empty() { vec![String::new()] } else { r.methods.clone() };
            for m in methods {
                let route = r.clone();
                let label =
                    if r.methods.len() > 1 { trf("Generate HTTP Request ({method})", &[("method", &m)]) } else { tr("Generate HTTP Request").to_string() };
                sub.push(Entry::Item {
                    label,
                    shortcut: String::new(),
                    enabled: true,
                    run: Rc::new(move |this: &mut Workspace, window, cx| this.http_generate(&m, &route, window, cx)),
                });
            }
            let shown = r.clone();
            sub.push(Entry::Item {
                label: tr("Show in Endpoints").into(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| this.show_in_endpoints(&shown, window, cx)),
            });
            entries.push(Entry::Submenu { label, entries: sub });
        }
        // One route: its actions right away.
        if let [Entry::Submenu { entries: only, .. }] = entries.as_mut_slice() {
            let only = std::mem::take(only);
            entries = only;
        }
        if !entries.is_empty() {
            self.open_menu(at, entries, cx);
        }
    }

    /// The requests that reach a route, in the Find window (or the one, opened).
    pub(super) fn find_requests(&mut self, r: web::Route, window: &mut Window, cx: &mut Context<Self>) {
        self.with_web(window, cx, move |this, idx, window, cx| {
            let locs = idx.requests_to(&r);
            if locs.is_empty() {
                this.status = trf("No requests to {route} in .http files or tests", &[("route", &route_label(&r))]);
            } else {
                this.go_to_locs(trf("Requests to {route}", &[("route", &route_label(&r))]), locs, window, cx);
            }
            cx.notify();
        });
    }

    /// Opens the Endpoints window with a route selected.
    fn show_in_endpoints(&mut self, r: &web::Route, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.endpoints_model(window, cx);
        if self.bottom != Some(BottomTool::Endpoints) {
            self.toggle_bottom(BottomTool::Endpoints, window, cx);
        }
        model.update(cx, |m, cx| m.show(r, cx));
    }

    /// The editor, its file, text and caret (or `at`) as a byte offset.
    fn web_context(ed: &Entity<Editor>, at: Option<usize>, cx: &gpui::App) -> Option<(PathBuf, String, usize)> {
        let e = ed.read(cx);
        let path = e.path.clone()?;
        let rope = e.buffer.rope();
        let pos = at.unwrap_or_else(|| e.buffer.primary().head).min(rope.len_chars());
        Some((path, e.text_string(), rope.char_to_byte(pos)))
    }

    /// Ctrl+B / Ctrl+Click on a web reference; false when there is none at the place (the
    /// caller goes on with Go to Declaration).
    pub(super) fn web_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, text, byte)) = Self::web_context(ed, at, cx) else { return false };
        let is_py = path.extension().is_some_and(|e| e == "py" || e == "pyi");
        let is_http = http_client::is_http_path(&path);
        let request = if is_http {
            web::http_file_request(&text, byte)
        } else if is_py {
            web::python_request(&text, byte)
        } else {
            None
        };
        if let Some(req) = request {
            // The address of another server: no handler here, but a link to open.
            let link = at.and_then(|pos| ed.read(cx).web_link_at(pos));
            self.with_web(window, cx, move |this, idx, window, cx| {
                let locs = idx.request_targets(&req);
                let shown = format!("{} {}", req.method.as_deref().unwrap_or(""), req.path).trim().to_string();
                if let Some(link) = link.filter(|_| locs.is_empty()) {
                    this.open_web_link(&link.url, cx);
                } else if locs.is_empty() {
                    this.status = trf("No route of the project handles {request}", &[("request", &shown)]);
                } else {
                    this.go_to_locs(trf("Handlers of {request}", &[("request", &shown)]), locs, window, cx);
                }
                cx.notify();
            });
            return true;
        }
        if is_http {
            return false;
        }
        let r = if is_py { web::python_ref(&text, byte) } else { web::template_ref(&text, byte) };
        let Some(r) = r else { return false };
        self.with_web(window, cx, move |this, idx, window, cx| {
            let locs = idx.resolve(&path, &r);
            let (missing, title, name) = match &r {
                Ref::Template(n) if idx.template_dirs.is_empty() => {
                    (i18n::mark("Cannot find template '{name}': the project has no templates folder"), i18n::mark("Template '{name}'"), n)
                }
                Ref::Template(n) => (i18n::mark("Cannot find template '{name}'"), i18n::mark("Template '{name}'"), n),
                Ref::Url(n) => (i18n::mark("Cannot find URL name '{name}'"), i18n::mark("URL name '{name}'"), n),
                Ref::Module(n) => (i18n::mark("Cannot find module '{name}'"), i18n::mark("Module '{name}'"), n),
                Ref::Attribute { chain, .. } => (i18n::mark("Cannot find '{name}' in the models"), i18n::mark("'{name}'"), chain),
                Ref::Static(n) => (i18n::mark("Cannot find static file '{name}'"), i18n::mark("Static file '{name}'"), n),
            };
            if locs.is_empty() {
                this.status = trf(missing, &[("name", name)]);
            } else {
                this.go_to_locs(trf(title, &[("name", name)]), locs, window, cx);
            }
            cx.notify();
        });
        true
    }

    /// Completion in a template (tags, filters, variables, template and URL names, static
    /// files) or of those names in a Python string; false when the caret is in none of them.
    /// `explicit`: asked for with the shortcut, so an empty answer is reported.
    pub(super) fn web_completion(&mut self, ed: &Entity<Editor>, explicit: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, text, byte)) = Self::web_context(ed, None, cx) else { return false };
        let spot = if ed.read(cx).is_python() {
            web::python_spot(&text, byte)
        } else if self.is_template(&path) {
            web::template_spot(&text, byte)
        } else {
            None
        };
        let Some((want, start)) = spot else { return false };
        let start = ed.read(cx).buffer.rope().byte_to_char(start);
        let ed = ed.downgrade();
        self.with_web(window, cx, move |this, _, _, cx| {
            let Some(idx) = this.web.index.clone() else { return };
            let task = cx.background_executor().spawn(async move { idx.complete(&path, &text, byte, want) });
            cx.spawn(async move |this, cx| {
                // The badge: tags as keywords, filters as properties, variables as values.
                // None is a function kind: those would get a call's brackets.
                let kind = match want {
                    web::Want::Tag => 14,
                    web::Want::Filter => 10,
                    web::Want::Attribute => 5,
                    web::Want::Variable => 6,
                    _ => 17,
                };
                let items: Vec<lsp::CompletionItem> = task
                    .await
                    .into_iter()
                    .map(|i| lsp::CompletionItem {
                        insert: i.label.clone(),
                        label: i.label,
                        detail: i.detail,
                        kind,
                        sort: String::new(),
                        range: None,
                        resolve: None,
                        extra: Vec::new(),
                        doc: String::new(),
                    })
                    .collect();
                let shown = !items.is_empty() && ed.update(cx, |e, cx| e.show_name_completion(items, start, cx)).unwrap_or(false);
                if explicit && !shown {
                    let _ = this.update(cx, |this, cx| {
                        this.status = tr("No suggestions").into();
                        cx.notify();
                    });
                }
            })
            .detach();
        });
        true
    }

    /// A page or Jinja2 file of a project that has templates.
    fn is_template(&self, path: &Path) -> bool {
        match path.extension().and_then(|e| e.to_str()) {
            Some("jinja" | "jinja2" | "j2" | "djhtml") => true,
            Some("html" | "htm") => self.web.index.as_ref().is_some_and(|i| i.is_web()),
            _ => false,
        }
    }

    /// A character typed in a template or a Python string: closes `{%`, completes names as
    /// they are typed. True when the character is in a tag or name completed here.
    pub(super) fn web_typed(&mut self, ed: &Entity<Editor>, c: char, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let python = ed.read(cx).is_python();
        if !python {
            let Some(path) = ed.read(cx).path.clone() else { return false };
            if !self.is_template(&path) {
                return false;
            }
            if c == '%' {
                return ed.update(cx, close_tag);
            }
        }
        if ed.read(cx).completion_open() {
            return false;
        }
        let names = c.is_alphanumeric() || matches!(c, '_' | '"' | '\'' | '/' | ':');
        let before: String = {
            let e = ed.read(cx);
            let (line, col) = e.caret_line_col();
            e.buffer.line(line).chars().take(col).collect()
        };
        let wanted = if python {
            // Only strings, and only then is the whole text looked at.
            names && before.contains(['"', '\''])
        } else {
            // `{% `: the tags; `x|`: the filters. A space elsewhere opens nothing.
            names || matches!(c, '|' | '.') || c == ' ' && before.trim_end().ends_with("{%")
        };
        wanted && self.web_completion(ed, false, window, cx)
    }

    /// One place: go there. Several: list them in the Find window.
    fn go_to_locs(&mut self, title: String, locs: Vec<Loc>, window: &mut Window, cx: &mut Context<Self>) {
        if let [l] = locs.as_slice() {
            self.navigate_to(NavPos { path: l.path.clone(), line: l.line, col: l.col }, window, cx);
            return;
        }
        let usages = locs.into_iter().map(|l| (l.path, l.line, l.col..l.col)).collect();
        self.show_usages(title, usages, window, cx);
    }

    /// Ctrl+Alt+Home: a template's views (and templates that extend or include it), or a
    /// view's templates.
    pub(super) fn goto_related(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let Some((path, text, byte)) = Self::web_context(&ed, None, cx) else { return };
        let is_py = path.extension().is_some_and(|e| e == "py");
        self.with_web(window, cx, move |this, idx, window, cx| {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let locs = if is_py {
                let names = web::templates_in_scope(&text, byte);
                let mut v: Vec<Loc> = names.iter().flat_map(|n| idx.resolve(&path, &Ref::Template(n.clone()))).collect();
                v.dedup();
                v
            } else {
                idx.template_usages(&path)
            };
            if locs.is_empty() {
                this.status = if is_py { tr("No templates used here").into() } else { trf("No views or templates use {file}", &[("file", &name)]) };
            } else {
                let title = if is_py { tr("Templates").to_string() } else { trf("Related to {file}", &[("file", &name)]) };
                this.go_to_locs(title, locs, window, cx);
            }
            cx.notify();
        });
    }
}

// --- Endpoints tool window ----------------------------------------------------------------

/// The Endpoints tool window as `Workspace` holds it: its focus and its model, which is
/// created the first time the window opens.
pub struct Endpoints {
    pub focus: FocusHandle,
    model: Option<Entity<EndpointsModel>>,
}

impl Endpoints {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self { focus: cx.focus_handle(), model: None }
    }

    /// A new index: the window lists its routes.
    fn index_changed(&self, idx: &Arc<Index>, cx: &mut gpui::App) {
        if let Some(m) = &self.model {
            m.update(cx, |m, cx| m.set_index(idx.clone(), cx));
        }
    }

    /// Selects the `i`th route.
    #[cfg(feature = "smoke")]
    pub fn select(&self, i: usize, cx: &mut gpui::App) {
        if let Some(m) = &self.model {
            m.update(cx, |m, _| m.select_route(i));
        }
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_model(&self) -> Option<Entity<EndpointsModel>> {
        self.model.clone()
    }

    /// The filter, while the window is on screen.
    pub(super) fn field(&self, cx: &gpui::App) -> Option<Entity<Editor>> {
        self.model.as_ref().map(|m| m.read(cx).filter.clone())
    }
}

/// What the Endpoints model asks of the workspace.
pub enum EndpointsEvent {
    /// Go to a route's view.
    Open(Loc),
    /// Refresh: scan the project again.
    Rescan,
    /// Esc: back to the editor.
    FocusEditor,
    /// Right click on a route: its menu at this point.
    Menu(Box<web::Route>, gpui::Point<gpui::Pixels>),
    /// The page of the whole API: where to take it from, at this point.
    Api(gpui::Point<gpui::Pixels>),
}

/// What a key in the Endpoints window did.
pub enum EndpointsKey {
    /// Not a key of the window.
    NotMine,
    Done,
    /// Done, and the workspace has to do this now (in the same turn, so the caller sees it).
    Then(EndpointsEvent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    /// A file that declares routes, and how many of them are shown.
    File(PathBuf, usize),
    /// By its number in the index.
    Route(usize),
}

/// The routes of the project's last web index, and the window that lists them by the file
/// that declares them.
pub struct EndpointsModel {
    root: PathBuf,
    focus: FocusHandle,
    /// `None` until the first scan ends.
    index: Option<Arc<Index>>,
    filter: Entity<Editor>,
    /// Only routes of this method.
    method: Option<String>,
    /// Files whose routes are hidden.
    folded: HashSet<PathBuf>,
    lines: Vec<Line>,
    /// A line.
    selected: usize,
    scroll: UniformListScrollHandle,
}

/// Whether a route answers `method`; one that does not say answers any.
fn answers(r: &web::Route, method: &str) -> bool {
    r.methods.is_empty() || r.methods.iter().any(|m| m == method)
}

/// The lines for the routes that pass the filters: `words` are looked for in the path, the
/// name and the handler. Files come in the order of their first route.
fn endpoint_lines(routes: &[web::Route], words: &str, method: Option<&str>, folded: &HashSet<PathBuf>) -> Vec<Line> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let mut files: Vec<(&PathBuf, Vec<usize>)> = Vec::new();
    let mut of: HashMap<&PathBuf, usize> = HashMap::new();
    for (i, r) in routes.iter().enumerate() {
        let text = || format!("{} {} {} {}", r.methods.join(" "), r.path, r.name.as_deref().unwrap_or(""), r.handler).to_lowercase();
        if method.is_some_and(|m| !answers(r, m)) || !words.is_empty() && { let t = text(); !words.iter().all(|w| t.contains(w.as_str())) } {
            continue;
        }
        let at = *of.entry(&r.at.path).or_insert_with(|| {
            files.push((&r.at.path, Vec::new()));
            files.len() - 1
        });
        files[at].1.push(i);
    }
    let mut out = Vec::new();
    for (path, routes) in files {
        out.push(Line::File(path.clone(), routes.len()));
        if !folded.contains(path) {
            out.extend(routes.into_iter().map(Line::Route));
        }
    }
    out
}

impl EventEmitter<EndpointsEvent> for EndpointsModel {}

impl EndpointsModel {
    /// The window for the project at `root`, with the index scanned so far; `focus` is the
    /// tool window's.
    pub fn new(root: PathBuf, focus: FocusHandle, index: Option<Arc<Index>>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.is_field = true;
            e.buffer.auto_pairs = false;
            e
        });
        cx.observe(&filter, |this: &mut Self, _, cx| this.list(cx)).detach();
        let mut m = Self { root, focus, index, filter, method: None, folded: HashSet::new(), lines: Vec::new(), selected: 0, scroll: UniformListScrollHandle::new() };
        m.list(cx);
        m
    }

    pub fn set_index(&mut self, idx: Arc<Index>, cx: &mut Context<Self>) {
        // Another scan gives other numbers.
        let was = self.route().cloned();
        self.index = Some(idx);
        if self.method.as_ref().is_some_and(|m| !self.methods().contains(m)) {
            self.method = None;
        }
        self.list(cx);
        if let Some(i) = was.and_then(|r| self.number_of(&r)) {
            self.select_route(i);
        }
        cx.notify();
    }

    fn routes(&self) -> &[web::Route] {
        self.index.as_ref().map_or(&[], |x| &x.routes)
    }

    fn number_of(&self, r: &web::Route) -> Option<usize> {
        let all = self.routes();
        let same = |x: &&web::Route| x.path == r.path && x.methods == r.methods && x.at.path == r.at.path;
        all.iter().position(|x| same(&x) && x.at == r.at).or_else(|| all.iter().position(|x| same(&x)))
    }

    /// The selected route.
    fn route(&self) -> Option<&web::Route> {
        match self.lines.get(self.selected)? {
            Line::Route(i) => self.routes().get(*i),
            Line::File(..) => None,
        }
    }

    /// The methods the project's routes answer, the usual ones first.
    fn methods(&self) -> Vec<String> {
        const USUAL: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
        let mut all: Vec<String> = self.routes().iter().flat_map(|r| r.methods.iter().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        all.sort_by_key(|m| USUAL.iter().position(|u| u == m).unwrap_or(USUAL.len()));
        all
    }

    /// Makes the lines again, with the same one selected.
    fn list(&mut self, cx: &mut Context<Self>) {
        let words = self.filter.read(cx).text_string();
        let lines = endpoint_lines(self.routes(), &words, self.method.as_deref(), &self.folded);
        if lines == self.lines {
            return;
        }
        let was = self.lines.get(self.selected).cloned();
        self.lines = lines;
        let first = self.lines.iter().position(|l| matches!(l, Line::Route(_))).unwrap_or(0);
        self.selected = match was {
            Some(Line::File(p, _)) => self.lines.iter().position(|l| matches!(l, Line::File(x, _) if *x == p)),
            Some(l) => self.lines.iter().position(|x| *x == l),
            None => None,
        }
        .unwrap_or(first);
        cx.notify();
    }

    /// Selects route `i` when it is listed.
    fn select_route(&mut self, i: usize) {
        if let Some(at) = self.lines.iter().position(|l| *l == Line::Route(i)) {
            self.selected = at;
        }
    }

    /// Selects a route, whatever hides it.
    fn show(&mut self, r: &web::Route, cx: &mut Context<Self>) {
        let Some(i) = self.number_of(r) else { return };
        self.folded.remove(&r.at.path);
        self.list(cx);
        if !self.lines.contains(&Line::Route(i)) {
            self.method = None;
            self.filter.update(cx, |e, cx| {
                let all = 0..e.buffer.len_chars();
                e.buffer.replace_ranges(vec![(all, String::new())]);
                cx.notify();
            });
            self.list(cx);
        }
        self.select_route(i);
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Center);
        cx.notify();
    }

    fn fold(&mut self, path: PathBuf, fold: bool, cx: &mut Context<Self>) {
        if fold {
            self.folded.insert(path.clone());
        } else {
            self.folded.remove(&path);
        }
        self.list(cx);
        if let Some(i) = self.lines.iter().position(|l| matches!(l, Line::File(p, _) if *p == path)) {
            self.selected = i;
        }
        cx.notify();
    }

    /// Selects a line: a route says where its view is, a file folds or unfolds.
    fn activate(&mut self, i: usize, cx: &mut Context<Self>) -> Option<EndpointsEvent> {
        self.selected = i;
        cx.notify();
        match self.lines.get(i)?.clone() {
            Line::File(p, _) => {
                let fold = !self.folded.contains(&p);
                self.fold(p, fold, cx);
                None
            }
            Line::Route(_) => self.route().map(|r| EndpointsEvent::Open(r.handler_at.clone().unwrap_or_else(|| r.at.clone()))),
        }
    }

    /// What is listed, for the smokes: `urls.py 2`, `GET /items`.
    #[cfg(feature = "smoke")]
    pub fn smoke_lines(&self) -> Vec<String> {
        let line = |l: &Line| match l {
            Line::File(p, n) => format!("{} {n}", p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/")),
            Line::Route(i) => route_label(&self.routes()[*i]),
        };
        self.lines.iter().map(line).collect()
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_filter(&mut self, words: &str, method: Option<&str>, cx: &mut Context<Self>) {
        self.method = method.map(str::to_string);
        self.filter.update(cx, |e, cx| {
            let all = 0..e.buffer.len_chars();
            e.buffer.replace_ranges(vec![(all, words.into())]);
            cx.notify();
        });
        self.list(cx);
    }

    /// A key pressed with the window focused and no modifier held.
    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) -> EndpointsKey {
        let n = self.lines.len();
        let sel = self.selected;
        match key {
            "left" | "right" if n > 0 => {
                let path = match &self.lines[sel.min(n - 1)] {
                    Line::File(p, _) => Some(p.clone()),
                    Line::Route(_) => self.route().map(|r| r.at.path.clone()),
                };
                if let Some(p) = path {
                    self.fold(p, key == "left", cx);
                }
            }
            "up" | "down" if n > 0 => {
                self.selected = if key == "up" { sel.saturating_sub(1) } else { (sel + 1).min(n - 1) };
                self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
            }
            "enter" => {
                if let Some(ev) = self.activate(sel, cx) {
                    return EndpointsKey::Then(ev);
                }
            }
            "escape" => return EndpointsKey::Then(EndpointsEvent::FocusEditor),
            _ => return EndpointsKey::NotMine,
        }
        cx.notify();
        EndpointsKey::Done
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let line = self.lines.get(i)?;
        let sel = self.selected == i;
        let rel = |p: &Path| p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let row = div()
            .id(("endpoint-row", i))
            .w_full()
            .h(ui_px(22.))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(12.))
            .whitespace_nowrap()
            .overflow_hidden()
            .cursor_pointer()
            .when(sel, |d| d.bg(Theme::selection_row()))
            .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, w, cx| {
                    w.focus(&this.focus);
                    if let Some(ev) = this.activate(i, cx) {
                        cx.emit(ev);
                    }
                }),
            );
        let r = match line {
            Line::Route(at) => self.routes().get(*at)?,
            Line::File(path, n) => {
                let icon = if self.folded.contains(path) { "chevron-right" } else { "chevron-down" };
                return Some(
                    row.gap(px(6.))
                        .child(crate::icons::ui_icon(icon, 12., Theme::text_muted()))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).child(rel(path)))
                        .child(div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(n.to_string()))
                        .into_any_element(),
                );
            }
        };
        let methods = if r.methods.is_empty() { "ANY".to_string() } else { r.methods.join(" ") };
        let color = method_color(r.methods.first().map_or("", String::as_str));
        let place = r.handler_at.as_ref().unwrap_or(&r.at);
        let detail = format!("{}  {}:{}", r.name.clone().unwrap_or_else(|| r.handler.clone()), rel(&place.path), place.line + 1);
        Some(
            row.pl(px(30.))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                        w.focus(&this.focus);
                        this.selected = i;
                        if let Some(r) = this.route() {
                            cx.emit(EndpointsEvent::Menu(Box::new(r.clone()), e.position));
                        }
                        cx.notify();
                    }),
                )
                .child(div().min_w(ui_px(84.)).flex_shrink_0().text_size(ui_px(11.5)).font_family(mono_font()).text_color(color).child(methods))
                .child(div().font_family(mono_font()).text_color(Theme::text()).child(r.path.clone()))
                .child(div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(detail))
                .into_any_element(),
        )
    }
}

/// The color of a request method.
pub(crate) fn method_color(method: &str) -> gpui::Hsla {
    match method {
        "GET" | "" => Theme::syntax(syntax::Highlight::String),
        "POST" => Theme::syntax(syntax::Highlight::Keyword),
        "DELETE" => Theme::error(),
        _ => Theme::syntax(syntax::Highlight::Number),
    }
}

impl Render for EndpointsModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.routes().len();
        let summary = match &self.index {
            None => tr("Scanning…").to_string(),
            Some(idx) => {
                let mut fws: Vec<&str> = idx.routes.iter().map(|r| r.framework.name()).collect();
                fws.dedup();
                let count = if n == 1 { tr("1 endpoint").to_string() } else { trf("{n} endpoints", &[("n", &n.to_string())]) };
                format!("{count}{}", if fws.is_empty() { String::new() } else { format!(" · {}", fws.join(", ")) })
            }
        };
        let focused = self.filter.read(cx).focus_handle(cx).is_focused(window);
        let methods = self.methods();
        let chips = methods.iter().filter(|_| methods.len() > 1).map(|m| {
            let (m, on) = (m.clone(), self.method.as_ref() == Some(m));
            crate::ui_kit::chip(gpui::SharedString::from(format!("endpoints-{m}")), m.clone(), on, false).h(ui_px(22.)).px(px(7.)).flex_shrink_0().text_size(ui_px(11.5)).on_click(cx.listener(move |this, _, _, cx| {
                this.method = (this.method.as_ref() != Some(&m)).then(|| m.clone());
                this.list(cx);
                cx.notify();
            }))
        });
        let chips: Vec<_> = chips.collect();
        let toolbar = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .pl(px(12.))
            .pr(px(6.))
            .h(px(crate::ui_kit::header_h()))
            .border_b_1()
            .border_color(Theme::divider())
            .child(crate::ui_kit::tool_title(tr("Endpoints")))
            .child(
                div()
                    .id("endpoints-refresh")
                    .size(ui_px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_color(Theme::accent())
                    .hover(|s| s.bg(Theme::hover_row()))
                    .active(|s| s.bg(Theme::press()))
                    .child("↻")
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Rescan the project").into())).into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EndpointsEvent::Rescan))),
            )
            .when(n > 0, |d| {
                d.child(crate::ui_kit::editor_field(&self.filter, tr("Filter"), focused, false, crate::ui_kit::COMPACT_H, cx).w(ui_px(170.)))
                    .children(chips)
            })
            .child(div().flex_1().min_w_0().truncate().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(summary))
            .child(
                crate::ui_kit::header_action("endpoints-api")
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Read and try the project's API by its OpenAPI schema").into())).into())
                    .child(crate::icons::ui_icon("tw-api-docs", 14., Theme::text_muted()))
                    .on_click(cx.listener(|_, e: &gpui::ClickEvent, _, cx| cx.emit(EndpointsEvent::Api(e.position())))),
            );
        let empty = n == 0 && self.index.is_some();
        let list = div()
            .id("endpoints-list")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .text_size(ui_px(13.))
            .when(empty, |d| d.child(div().p(px(10.)).text_color(Theme::text_dim()).child(tr("No Django, FastAPI or Flask routes found in the project"))))
            .when(n > 0 && self.lines.is_empty(), |d| d.child(div().p(px(10.)).text_color(Theme::text_dim()).child(tr("No endpoint passes the filter"))))
            .when(!self.lines.is_empty(), |d| {
                d.child(
                    uniform_list(
                        "endpoint-rows",
                        self.lines.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _window, cx| range.filter_map(|i| this.row(i, cx)).collect()),
                    )
                    .flex_1()
                    .track_scroll(self.scroll.clone()),
                )
            });
        div().id("endpoints-window").size_full().flex().flex_col().child(toolbar).child(list)
    }
}

impl Workspace {
    /// The Endpoints model, created on first use.
    fn endpoints_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<EndpointsModel> {
        if let Some(m) = &self.endpoints.model {
            return m.clone();
        }
        let m = cx.new(|cx| EndpointsModel::new(self.root.clone(), self.endpoints.focus.clone(), self.web.index.clone(), cx));
        cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_endpoints_event(ev, window, cx)).detach();
        self.endpoints.model = Some(m.clone());
        m
    }

    fn on_endpoints_event(&mut self, ev: &EndpointsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            EndpointsEvent::Open(l) => self.navigate_to(NavPos { path: l.path.clone(), line: l.line, col: l.col }, window, cx),
            EndpointsEvent::Rescan => {
                self.web.stale = true;
                self.scan_web(Some(window), cx);
            }
            EndpointsEvent::FocusEditor => self.focus_editor(window, cx),
            EndpointsEvent::Menu(r, at) => self.endpoint_menu(r, *at, cx),
            EndpointsEvent::Api(at) => self.api_sources_menu(*at, cx),
        }
        cx.notify();
    }

    /// Right click on a route: go to its view, or add a request for it to `requests.http`.
    fn endpoint_menu(&mut self, r: &web::Route, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        use super::menu_ui::Entry;
        use std::rc::Rc;
        let l = r.handler_at.clone().unwrap_or_else(|| r.at.clone());
        let mut entries = vec![Entry::Item {
            label: tr("Jump to Source").into(),
            shortcut: "Enter".into(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, window, cx| this.navigate_to(NavPos { path: l.path.clone(), line: l.line, col: l.col }, window, cx)),
        }];
        // A route with several methods gets one entry per method.
        let methods = if r.methods.is_empty() { vec![String::new()] } else { r.methods.clone() };
        for m in methods {
            let route = r.clone();
            let label = if r.methods.len() > 1 { trf("Generate HTTP Request ({method})", &[("method", &m)]) } else { tr("Generate HTTP Request").to_string() };
            entries.push(Entry::Item {
                label,
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| this.http_generate(&m, &route, window, cx)),
            });
        }
        entries.push(Entry::Separator);
        entries.push(Entry::Item {
            label: tr(keymap::Action::RequestsFromOpenApi.info().title).into(),
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(|this: &mut Workspace, window, cx| this.open_openapi(None, window, cx)),
        });
        self.open_menu(at, entries, cx);
    }

    pub(super) fn toggle_endpoints_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.endpoints_model(window, cx);
        self.toggle_bottom(BottomTool::Endpoints, window, cx);
        if self.bottom == Some(BottomTool::Endpoints) {
            if self.web.index.is_none() || self.web.stale {
                self.scan_web(Some(window), cx);
            }
            window.focus(&self.endpoints.focus);
        }
        cx.notify();
    }

    pub(super) fn endpoints_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.endpoints.focus.is_focused(window) {
            return false;
        }
        let Some(m) = self.endpoints.model.clone() else { return false };
        let mods = &e.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return false;
        }
        match m.update(cx, |m, cx| m.key(&e.keystroke.key, cx)) {
            EndpointsKey::NotMine => false,
            EndpointsKey::Done => true,
            EndpointsKey::Then(ev) => {
                self.on_endpoints_event(&ev, window, cx);
                true
            }
        }
    }

    pub(super) fn render_endpoints(&self) -> gpui::AnyElement {
        match &self.endpoints.model {
            Some(m) => m.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }
}

/// `GET /items/{item_id}`; `/polls/<int:pk>/` for a Django route (any method).
pub(super) fn route_label(r: &web::Route) -> String {
    if r.methods.is_empty() {
        r.path.clone()
    } else {
        format!("{} {}", r.methods.join(", "), r.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_are_listed_by_file() {
        let route = |file: &str, methods: &[&str], path: &str| web::Route {
            framework: web::Framework::FastApi,
            methods: methods.iter().map(|m| m.to_string()).collect(),
            path: path.into(),
            name: None,
            handler: "handler".into(),
            at: web::Loc { path: file.into(), line: 0, col: 0 },
            handler_at: None,
        };
        let all = [route("b.py", &["GET"], "/items"), route("a.py", &["POST"], "/users"), route("b.py", &["PUT", "PATCH"], "/items/{id}"), route("a.py", &[], "/any")];
        let shown = |words: &str, method: Option<&str>, folded: &[&str]| -> String {
            let folded = folded.iter().map(PathBuf::from).collect();
            let line = |l: &Line| match l {
                Line::File(p, n) => format!("{}:{n}", p.display()),
                Line::Route(i) => i.to_string(),
            };
            endpoint_lines(&all, words, method, &folded).iter().map(line).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(shown("", None, &[]), "b.py:2 0 2 a.py:2 1 3");
        assert_eq!(shown("", None, &["b.py"]), "b.py:2 a.py:2 1 3");
        assert_eq!(shown("ITEMS", None, &[]), "b.py:2 0 2");
        assert_eq!(shown("", Some("PATCH"), &[]), "b.py:1 2 a.py:1 3", "a route that does not say answers any");
        assert_eq!(shown("nothing", None, &[]), "");
    }
}
