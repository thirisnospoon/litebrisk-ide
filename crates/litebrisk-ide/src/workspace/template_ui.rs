//! The preview of Django and Jinja templates (`template_view.rs`) and the project: which files
//! get one, the interpreter, the sample data kept for each, the browser.

use super::companion_ui::{Companion, ViewPrefs};
use super::Workspace;
use crate::editor::Editor;
use crate::template_view::{is_template, Mode, TemplateEvent, TemplateView};
use gpui::{prelude::*, Context, Entity, Window};
use i18n::{tr, trf};
use serde_json::{json, Map, Value};
use std::path::Path;

const DATA_FILE: &str = "template-data.json";

impl Workspace {
    fn template_data(&self) -> Map<String, Value> {
        let text = std::fs::read_to_string(project::state_file(&self.root, DATA_FILE)).ok();
        text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Keeps a template's sample data; None forgets it.
    fn keep_template_data(&mut self, rel: &str, data: Option<&str>) {
        let mut all = self.template_data();
        let old = all.get(rel).and_then(Value::as_str);
        if old == data {
            return;
        }
        match data {
            Some(d) => all.insert(rel.to_string(), json!(d)),
            None => all.remove(rel),
        };
        let text = serde_json::to_string_pretty(&all).unwrap_or_default();
        let saved = project::create_state_dir(&self.root).and_then(|()| platform::fs::write_atomic(&project::state_file(&self.root, DATA_FILE), text.as_bytes()));
        if let Err(e) = saved {
            self.status = trf("Cannot save the sample data: {error}", &[("error", &e.to_string())]);
        }
    }

    /// Wraps the editor of a template; false when the file is none.
    pub(super) fn attach_template(&mut self, ed: &Entity<Editor>, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let e = ed.read(cx);
        if !settings::current().template_preview || e.read_error.is_some() || e.is_big() || !is_template(path, &e.text_string()) {
            return false;
        }
        let rel = self.rel(path);
        let prefs = self.companions.templates.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "template-view.json")));
        let mode = prefs.mode(&rel, Mode::from_key).unwrap_or(Mode::Text);
        let data = self.template_data().get(&rel).and_then(Value::as_str).map(str::to_string);
        let view = cx.new(|cx| TemplateView::new(ed, path.to_path_buf(), mode, data, cx));
        cx.subscribe_in(&view, window, move |t: &mut Self, v, ev: &TemplateEvent, window, cx| t.on_template_event(v, ev, &rel, window, cx)).detach();
        self.companions.map.insert(ed.entity_id(), Companion::Template(view));
        true
    }

    fn on_template_event(&mut self, v: &Entity<TemplateView>, ev: &TemplateEvent, rel: &str, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TemplateEvent::ModeChanged(m) => {
                if let Some(Err(e)) = self.companions.templates.as_mut().map(|p| p.choose(rel, m.key())) {
                    self.status = trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                }
            }
            TemplateEvent::NeedPython(asked) => {
                // Typing in a project that is not trusted does not bring its balloon up again.
                let python = if platform::trust::restricted() && !asked {
                    Err(tr("Restricted mode: the preview is made by the project's Python. Trust the project to see it.").into())
                } else {
                    self.helper_python(&self.root.clone(), cx)
                };
                let root = self.root.clone();
                v.update(cx, |v, cx| v.render_with(python, root, cx));
            }
            TemplateEvent::Data(d) => self.keep_template_data(rel, d.as_deref()),
            TemplateEvent::Open(path, line) => {
                if path.is_file() {
                    self.open_file(path, window, cx);
                    if let Some(ed) = self.active_editor().cloned() {
                        ed.update(cx, |e, cx| e.go_to_line(line.saturating_sub(1), cx));
                    }
                }
            }
            TemplateEvent::OpenLink(url) => {
                self.status = match crate::links::open_url(cx, url) {
                    Ok(()) => trf("Opening {url}", &[("url", url)]),
                    Err(e) => e,
                }
            }
            TemplateEvent::Live => {
                self.net_action(keymap::Action::LivePage, window, cx);
            }
            TemplateEvent::Browser(html) => {
                let opened = super::export_ui::temp_page(html).and_then(|p| crate::links::open_report(cx, &p));
                self.status = opened.map_or_else(|e| e, |()| tr("The page is open in your browser").into());
            }
        }
        cx.notify();
    }

    pub(super) fn template_view(&self, e: &Entity<Editor>) -> Option<Entity<TemplateView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Template(v)) => Some(v.clone()),
            _ => None,
        }
    }

    pub(super) fn active_template(&self) -> Option<Entity<TemplateView>> {
        self.template_view(self.active_editor()?)
    }

    pub(super) fn toggle_template_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_template() else {
            self.status = tr("Open a Django or Jinja template to see it with sample data").into();
            return;
        };
        v.update(cx, |v, cx| {
            let other = if v.mode() == Mode::Text { Mode::Split } else { Mode::Text };
            v.set_mode(other, window, cx);
        });
    }
}
