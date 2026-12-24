//! The page of an API (`api_view.rs`) and the project: the page of a schema file in the file's
//! tab, a tab for the schema of a running server, where a schema can be taken from, and the
//! environments its requests are sent with.

use super::companion_ui::{Companion, ViewPrefs};
use super::menu_ui::Entry as MenuEntry;
use super::{Tab, Workspace};
use crate::api_view::{ApiEvent, ApiView};
use crate::editor::{run_marks, Editor};
use gpui::prelude::*;
use gpui::{point, px, App, Context, Entity, Focusable as _, KeyDownEvent, Pixels, Point, Window};
use http_client::history::masked_url;
use http_client::openapi::{self, Source};
use http_client::Envs;
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The file requests of a page are added to, in the project root.
const REQUESTS_FILE: &str = "requests.http";
/// Schema files listed in the menu.
const MAX_FILES: usize = 8;

/// The keys of the two ways to show a schema file.
fn mode_key(page: bool) -> &'static str {
    if page { "page" } else { "text" }
}

fn mode_of(key: &str) -> Option<bool> {
    match key {
        "page" => Some(true),
        "text" => Some(false),
        _ => None,
    }
}

/// Files that are named as an OpenAPI schema.
fn named_schema(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    (name.contains("openapi") || name.contains("swagger")) && run_marks::may_be_schema(Path::new(&name))
}

impl Workspace {
    /// The source of a schema as typed: an address or a file of the project.
    pub(super) fn schema_source(&self, from: &str) -> Source {
        if from.contains("://") {
            Source::Url(from.into())
        } else {
            Source::File { path: self.root.join(from), root: self.root.clone() }
        }
    }

    /// Wraps the editor of a schema file; false when it is none.
    pub(super) fn attach_api(&mut self, ed: &Entity<Editor>, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let e = ed.read(cx);
        if e.read_error.is_some() || e.is_big() || !run_marks::may_be_schema(path) || openapi::schema_line(&e.text_string()).is_none() {
            return false;
        }
        let rel = self.rel(path);
        let prefs = self.companions.api.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "api-page.json")));
        let page = prefs.mode(&rel, mode_of).unwrap_or(false);
        let root = self.root.clone();
        let view = cx.new(|cx| ApiView::of_editor(ed, root, rel, page, cx));
        self.api_opened(&view, window, cx);
        self.companions.map.insert(ed.entity_id(), Companion::Api(view));
        true
    }

    fn api_opened(&mut self, view: &Entity<ApiView>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(view, window, |this, v, ev: &ApiEvent, window, cx| this.on_api_event(v, ev, window, cx)).detach();
        let home = view.read(cx).home.clone();
        let env = self.http_env_of(&home);
        view.update(cx, |v, _| v.env = env);
        self.api_read_envs(view, home, cx);
    }

    fn api_read_envs(&mut self, view: &Entity<ApiView>, home: PathBuf, cx: &mut Context<Self>) {
        let dir = home.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let task = cx.background_executor().spawn(async move { Envs::load(&dir) });
        let view = view.downgrade();
        cx.spawn(async move |_, cx| {
            let envs = task.await;
            let _ = view.update(cx, |v, cx| {
                v.env_names = envs.names;
                cx.notify();
            });
        })
        .detach();
    }

    fn on_api_event(&mut self, v: &Entity<ApiView>, ev: &ApiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ApiEvent::Status(s) => self.status = s.clone(),
            ApiEvent::OpenLink(url) => {
                self.status = match crate::links::open_url(cx, url) {
                    Ok(()) => trf("Opening {url}", &[("url", url)]),
                    Err(e) => e,
                }
            }
            ApiEvent::EnvMenu(at) => {
                let (home, env, names) = {
                    let v = v.read(cx);
                    (v.home.clone(), v.env.clone(), v.env_names.clone())
                };
                // The files may have changed since: read them again for next time.
                self.api_read_envs(v, home.clone(), cx);
                let (view, file) = (v.clone(), home.clone());
                let set = move |this: &mut Self, env: Option<String>, cx: &mut Context<Self>| {
                    view.update(cx, |v, cx| {
                        v.env = env.clone();
                        cx.notify();
                    });
                    this.http_keep_env(&file, env);
                };
                self.env_menu(&home, env, names, Rc::new(set), *at, cx);
            }
            ApiEvent::Add(text) => {
                if self.http_append(REQUESTS_FILE, "", text, window, cx) {
                    self.status = trf("Added a request to {file}", &[("file", REQUESTS_FILE)]);
                }
            }
            ApiEvent::Tree(title, text) => self.open_value_tree(title.clone(), text, window, cx),
            ApiEvent::Loaded => self.compare_ts_client(v, cx),
            ApiEvent::Client => {
                let (from, known) = {
                    let v = v.read(cx);
                    (v.from.clone(), v.old_client.is_some())
                };
                self.open_ts_client(Some(from), known, window, cx);
            }
            ApiEvent::PageChosen(page) => {
                let rel = v.read(cx).from.clone();
                if let Some(Err(e)) = self.companions.api.as_mut().map(|p| p.choose(&rel, mode_key(*page))) {
                    self.status = trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                }
            }
        }
        cx.notify();
    }

    /// Shows the page of a schema: `from` is a file of the project or an address.
    pub(super) fn open_api(&mut self, from: &str, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.schema_source(from.trim());
        if let Source::File { path, .. } = &source {
            self.open_file(path, window, cx);
            let page = self.active_editor().filter(|e| e.read(cx).path.as_ref() == Some(path)).cloned().and_then(|e| self.api_of(&e));
            match page {
                Some(v) => v.update(cx, |v, cx| v.show_page(true, window, cx)),
                None => self.show_toast(trf("{file} is not an OpenAPI schema", &[("file", from)]), true, cx),
            }
            return;
        }
        let known = self.tabs.iter().find_map(|t| match t {
            Tab::Api(v) if *v.read(cx).source() == source => Some(v.clone()),
            _ => None,
        });
        let view = match known {
            Some(v) => v,
            None => {
                let home = self.root.join(REQUESTS_FILE);
                let v = cx.new(|cx| ApiView::new(source, masked_url(from.trim()), home, cx));
                self.api_opened(&v, window, cx);
                v
            }
        };
        match self.tabs.iter().position(|t| matches!(t, Tab::Api(v) if *v == view)) {
            Some(i) => self.active = Some(i),
            None => {
                self.add_tab(Tab::Api(view.clone()));
                self.enforce_tab_limit(window, cx);
            }
        }
        window.focus(&view.read(cx).focus_handle(cx));
        view.update(cx, |v, cx| v.load(cx));
        cx.notify();
    }

    fn api_of(&self, e: &Entity<Editor>) -> Option<Entity<ApiView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Api(v)) => Some(v.clone()),
            _ => None,
        }
    }

    /// Every page there is.
    pub(super) fn api_pages(&self) -> Vec<Entity<ApiView>> {
        let tabs = self.all_tabs().filter_map(|t| if let Tab::Api(v) = t { Some(v.clone()) } else { None });
        let files = self.companions.map.values().filter_map(|c| if let Companion::Api(v) = c { Some(v.clone()) } else { None });
        tabs.chain(files).collect()
    }

    /// The page on screen: a tab of its own, or a schema file shown as one.
    pub(super) fn active_api(&self, cx: &App) -> Option<Entity<ApiView>> {
        if let Some(Tab::Api(v)) = self.active.and_then(|i| self.tabs.get(i)) {
            return Some(v.clone());
        }
        self.api_of(self.active_editor()?).filter(|v| v.read(cx).is_page())
    }

    pub(super) fn api_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.active_api(cx).is_some_and(|v| v.update(cx, |v, cx| v.key(e, window, cx)))
    }

    /// The page of the active schema file, else the choice of a schema.
    pub(super) fn api_page_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_editor().cloned().and_then(|e| self.api_of(&e)) {
            Some(v) => v.update(cx, |v, cx| {
                let page = !v.is_page();
                v.show_page(page, window, cx);
            }),
            None => self.api_sources_menu(point(px(120.), px(80.)), cx),
        }
    }

    /// Where a schema can be taken from: the running server, the files named as one.
    pub(super) fn api_sources_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let item = |label: String, from: String| MenuEntry::Item {
            label,
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, w, cx| this.open_api(&from, w, cx)),
        };
        let running = self.site_of_run(cx).and_then(|(url, _)| run::tunnel::Site::of(&url)).map(|s| s.url());
        let flask = self.web.index.as_ref().and_then(|i| i.routes.first()).is_some_and(|r| r.framework == web::Framework::Flask);
        let usual = if flask { "http://127.0.0.1:5000" } else { "http://127.0.0.1:8000" };
        let mut v = Vec::new();
        if let Some(url) = &running {
            v.push(item(trf("{url} (running)", &[("url", url)]), url.clone()));
        }
        if running.as_deref() != Some(usual) {
            v.push(item(usual.into(), usual.into()));
        }
        let files: Vec<String> = self.files.iter().flat_map(|l| l.files.iter()).filter(|f| named_schema(f)).take(MAX_FILES).cloned().collect();
        if !files.is_empty() {
            v.push(MenuEntry::Separator);
        }
        v.extend(files.into_iter().map(|f| item(f.clone(), f)));
        v.push(MenuEntry::Separator);
        v.push(MenuEntry::Item {
            label: tr("Other Address or File…").into(),
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(|this: &mut Workspace, w, cx| this.open_openapi(None, w, cx)),
        });
        self.open_menu(at, v, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_files_are_offered() {
        for (rel, yes) in [("docs/openapi.yaml", true), ("api/My-Swagger.JSON", true), ("schema.json", false), ("openapi.py", false), ("openapi/readme.md", false)] {
            assert_eq!(named_schema(rel), yes, "{rel}");
        }
        assert_eq!([mode_of(mode_key(true)), mode_of(mode_key(false)), mode_of("")], [Some(true), Some(false), None]);
    }
}
