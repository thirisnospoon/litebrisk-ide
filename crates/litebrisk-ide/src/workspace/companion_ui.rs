//! Views that wrap a file's editor in its tab: the Markdown preview (`markdown_view.rs`), the
//! table of a CSV file (`csv_view.rs`), the HTTP Client bar (`http_view.rs`), the table of
//! translations (`translations_ui.rs`), the preview of a template (`template_ui.rs`), the page of
//! an OpenAPI schema (`api_ui.rs`) and the tree of a JSON or XML file (`tree_ui.rs`). They are
//! made when such a file is opened, so nothing of them exists for other files. They hold the
//! editor weakly: the tab owns it, and a closed
//! tab's wrapper is dropped on the next open.
//!
//! Each file's view mode is kept in the project's state folder (`markdown-preview.json`,
//! `csv-view.json`); the last choice is the default for files opened later.

use super::translations_ui::Written;
use super::Workspace;
use crate::api_view::ApiView;
use crate::csv_view::{self, CsvEvent, CsvView};
use crate::editor::Editor;
use crate::http_view::{HttpFrame, HttpFrameEvent};
use crate::markdown_view::{MarkdownView, MdEvent, Mode};
use crate::template_view::TemplateView;
use crate::translations_view::TranslationsView;
use crate::tree_view::TreeView;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, EntityId, Window};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub enum Companion {
    Markdown(Entity<MarkdownView>),
    Http(Entity<HttpFrame>),
    Csv(Entity<CsvView>),
    Translations(Entity<TranslationsView>),
    Template(Entity<TemplateView>),
    Tree(Entity<TreeView>),
    Api(Entity<ApiView>),
}

#[derive(Default)]
pub struct Companions {
    pub(super) map: HashMap<EntityId, Companion>,
    md: Option<ViewPrefs>,
    csv: Option<ViewPrefs>,
    pub(super) translations: Option<ViewPrefs>,
    pub(super) templates: Option<ViewPrefs>,
    pub(super) trees: Option<ViewPrefs>,
    pub(super) api: Option<ViewPrefs>,
    /// What tables of translations wrote, by file, for their Undo.
    pub(super) written: Vec<(PathBuf, Written)>,
}

/// The view modes chosen for files, by their keys.
pub(super) struct ViewPrefs {
    path: PathBuf,
    default: Option<String>,
    files: BTreeMap<String, String>,
}

impl ViewPrefs {
    pub(super) fn load(path: PathBuf) -> Self {
        let v: Value = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let files = v
            .get("files")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        ViewPrefs { path, default: v.get("default").and_then(Value::as_str).map(str::to_string), files }
    }

    /// The mode of a file: chosen for it, or the last one chosen for any.
    pub(super) fn mode<M>(&self, file: &str, from_key: fn(&str) -> Option<M>) -> Option<M> {
        self.files.get(file).or(self.default.as_ref()).and_then(|k| from_key(k))
    }

    /// The mode chosen for this very file.
    pub(super) fn chosen(&self, file: &str) -> Option<&str> {
        self.files.get(file).map(String::as_str)
    }

    pub(super) fn choose(&mut self, file: &str, mode: &str) -> std::io::Result<()> {
        self.default = Some(mode.to_string());
        self.files.insert(file.to_string(), mode.to_string());
        let v = json!({ "default": self.default, "files": self.files });
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        platform::fs::write_atomic(&self.path, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes())
    }
}

pub fn is_markdown_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

/// The file `view` shows (its editor may have been renamed since it was opened).
fn view_path(view: &Entity<MarkdownView>, cx: &gpui::App) -> Option<PathBuf> {
    view.read(cx).editor()?.read(cx).path.clone()
}

impl Workspace {
    /// A newly opened editor: wrap it when it is a Markdown or HTTP file.
    pub(super) fn attach_companion(&mut self, ed: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        // Wrappers of closed tabs go now.
        self.companions.map.retain(|_, c| match c {
            Companion::Markdown(v) => v.read(cx).editor().is_some(),
            Companion::Http(f) => f.read(cx).editor().is_some(),
            Companion::Csv(v) => v.read(cx).editor().is_some(),
            Companion::Translations(v) => v.read(cx).editor().is_some(),
            Companion::Template(v) => v.read(cx).editor().is_some(),
            Companion::Tree(v) => v.read(cx).editor().is_some(),
            Companion::Api(v) => v.read(cx).editor().is_some(),
        });
        let Some(path) = ed.read(cx).path.clone() else { return };
        if is_markdown_path(&path) {
            let rel = self.rel(&path);
            let prefs = self.companions.md.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "markdown-preview.json")));
            let mode = prefs.mode(&rel, Mode::from_key).unwrap_or(Mode::Split);
            let view = cx.new(|cx| MarkdownView::new(ed, mode, cx));
            cx.subscribe_in(&view, window, move |this: &mut Self, view, ev: &MdEvent, window, cx| match ev {
                MdEvent::ModeChanged(m) => {
                    if let Some(Err(e)) = this.companions.md.as_mut().map(|p| p.choose(&rel, m.key())) {
                        this.status = i18n::trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                    }
                }
                MdEvent::OpenFile(p, anchor) => {
                    this.open_file(p, window, cx);
                    if let (Some(a), Some(v)) = (anchor, this.active_editor().cloned().and_then(|e| this.markdown_view(&e))) {
                        v.update(cx, |v, cx| {
                            v.scroll_to_anchor(a);
                            cx.notify();
                        });
                    }
                }
                MdEvent::RunCommands(block, at) => {
                    if let Some(path) = view_path(view, cx) {
                        this.open_doc_commands(&path, (**block).clone(), *at, window, cx);
                    }
                }
                MdEvent::Status(s) => {
                    this.status = s.clone();
                    cx.notify();
                }
            })
            .detach();
            self.companions.map.insert(ed.entity_id(), Companion::Markdown(view));
        } else if tabular::is_table_path(&path) {
            let rel = self.rel(&path);
            let prefs = self.companions.csv.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "csv-view.json")));
            // The text of a large file is not for the editor.
            let table = bigfile::load::is_big(&path);
            let mode = if table { csv_view::Mode::Table } else { prefs.mode(&rel, csv_view::Mode::from_key).unwrap_or(csv_view::Mode::Text) };
            let view = cx.new(|cx| CsvView::new(ed, mode, window, cx));
            let id = ed.entity_id();
            cx.subscribe_in(&view, window, move |this: &mut Self, _, ev: &CsvEvent, window, cx| {
                match ev {
                    CsvEvent::ModeChanged(m) => {
                        if let Some(Err(e)) = this.companions.csv.as_mut().map(|p| p.choose(&rel, m.key())) {
                            this.status = i18n::trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                        }
                        if *m == csv_view::Mode::Text {
                            this.table_to_text(id, &path, window, cx);
                        }
                    }
                    CsvEvent::Status(s) => this.status = s.clone(),
                    // Only rows of a tree have these.
                    CsvEvent::Cell(..) => {}
                }
                cx.notify();
            })
            .detach();
            self.companions.map.insert(ed.entity_id(), Companion::Csv(view));
        } else if super::http_ui::is_request_file(&path) {
            let frame = cx.new(|_| HttpFrame::new(ed));
            let weak_ed = ed.downgrade();
            cx.subscribe(&frame, move |this: &mut Self, frame, ev: &HttpFrameEvent, cx| {
                let Some(ed) = weak_ed.upgrade() else { return };
                match ev {
                    HttpFrameEvent::RunAll => this.http_run_all(&ed, cx),
                    HttpFrameEvent::EnvMenu(pos) => this.http_env_menu(frame, *pos, cx),
                }
            })
            .detach();
            self.http_frame_opened(&frame, &path, cx);
            self.companions.map.insert(ed.entity_id(), Companion::Http(frame));
        } else if !self.attach_template(ed, &path, window, cx) && !self.attach_api(ed, &path, window, cx) {
            self.attach_tree(ed, &path, window, cx);
            // These have the table of translations instead.
            self.offer_translations(ed, &path, window, cx);
        }
    }

    /// What the tab shows for this editor: its wrapper, or the editor itself.
    pub(super) fn editor_frame(&self, e: &Entity<Editor>) -> AnyElement {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Markdown(v)) => v.clone().into_any_element(),
            Some(Companion::Http(f)) => f.clone().into_any_element(),
            Some(Companion::Csv(v)) => v.clone().into_any_element(),
            Some(Companion::Translations(v)) => v.clone().into_any_element(),
            Some(Companion::Template(v)) => v.clone().into_any_element(),
            Some(Companion::Tree(v)) => v.clone().into_any_element(),
            Some(Companion::Api(v)) => v.clone().into_any_element(),
            None => e.clone().into_any_element(),
        }
    }

    pub(super) fn markdown_view(&self, e: &Entity<Editor>) -> Option<Entity<MarkdownView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Markdown(v)) => Some(v.clone()),
            _ => None,
        }
    }

    pub(super) fn csv_view(&self, e: &Entity<Editor>) -> Option<Entity<CsvView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Csv(v)) => Some(v.clone()),
            _ => None,
        }
    }

    /// Whether a large file opens as a table: a CSV one does, unless its text was chosen.
    pub(super) fn opens_as_table(&mut self, path: &Path) -> bool {
        let rel = self.rel(path);
        let prefs = self.companions.csv.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "csv-view.json")));
        tabular::is_table_path(path) && prefs.chosen(&rel) != Some(csv_view::Mode::Text.key())
    }

    pub(super) fn choose_table(&mut self, path: &Path) {
        let rel = self.rel(path);
        let prefs = self.companions.csv.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "csv-view.json")));
        if let Err(e) = prefs.choose(&rel, csv_view::Mode::Table.key()) {
            self.status = i18n::trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
        }
    }

    /// The active tab's file when it is shown as a table.
    pub(super) fn active_table(&self, cx: &App) -> Option<Entity<CsvView>> {
        if let Some(super::Tab::Document(v)) = self.active.and_then(|i| self.tabs.get(i)) {
            return v.read(cx).table().cloned();
        }
        if let Some(super::Tab::Chain(v)) = self.active.and_then(|i| self.tabs.get(i)) {
            return Some(v.read(cx).table().clone());
        }
        if let Some(super::Tab::Compare(v)) = self.active.and_then(|i| self.tabs.get(i)) {
            return Some(v.read(cx).table().clone());
        }
        if let Some(t) = self.active_tree(cx).and_then(|v| v.read(cx).table().cloned()) {
            return Some(t);
        }
        self.csv_view(self.active_editor()?).filter(|v| v.read(cx).mode() == csv_view::Mode::Table)
    }

    pub(super) fn toggle_csv_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_editor().and_then(|e| self.csv_view(e)) else {
            self.status = i18n::tr("Open a CSV or TSV file to see it as a table").into();
            return;
        };
        v.update(cx, |v, cx| {
            let other = if v.mode() == csv_view::Mode::Table { csv_view::Mode::Text } else { csv_view::Mode::Table };
            v.set_mode(other, window, cx);
        });
    }

    #[cfg(feature = "smoke")]
    pub(super) fn http_frame(&self, e: &Entity<Editor>) -> Option<Entity<HttpFrame>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Http(f)) => Some(f.clone()),
            _ => None,
        }
    }
}
