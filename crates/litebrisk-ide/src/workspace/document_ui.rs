//! Office documents, spreadsheets and Parquet files in tabs (`document_view.rs`), and the
//! project's Python for the views that ask it something.

use super::{Tab, Workspace};
use crate::document_view::{self, DocumentEvent, DocumentView};
use crate::helper_python::Python;
use gpui::{AppContext as _, Context, Entity, Window};
use i18n::tr;
use std::path::{Path, PathBuf};

impl Workspace {
    /// The interpreter that helps a view (local ones only), or why it cannot be asked. Its
    /// packages are the project's code: it runs for trusted projects only.
    pub(super) fn helper_python(&mut self, cwd: &Path, cx: &mut Context<Self>) -> Result<Python, String> {
        if !self.require_trust(cx) {
            return Err(tr("Restricted mode: this is done by the project's Python. Trust the project, then try again.").into());
        }
        if self.env.read(cx).ssh().is_some() {
            return Err(tr("This is done by a local interpreter; the project interpreter is on an SSH host.").into());
        }
        let exe = self.interpreter(cx).map(|i| i.path).unwrap_or_else(|| platform::python::Layout::host().default_python());
        #[cfg(feature = "smoke")]
        let exe = std::env::var_os("LITEBRISK_IDE_SMOKE_PYTHON").map(PathBuf::from).unwrap_or(exe);
        let env = super::notebook_ui::kernel_env(&self.root, &exe);
        Ok(Python { exe, env, cwd: cwd.to_path_buf() })
    }

    /// Shows the file in a tab; false when it is not one of these, or they are switched off.
    pub(super) fn open_document(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(kind) = document_view::kind(path).filter(|_| settings::current().documents_in_tabs) else { return false };
        let path = path.to_path_buf();
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path.clone());
        self.recent.truncate(50);
        match self.tabs.iter().position(|t| matches!(t, Tab::Document(v) if v.read(cx).path == path)) {
            Some(i) => self.active = Some(i),
            None => {
                let v = cx.new(|cx| DocumentView::new(path.clone(), kind, window, cx));
                cx.subscribe(&v, |this, v, ev: &DocumentEvent, cx| this.on_document_event(v, ev, cx)).detach();
                self.add_tab(Tab::Document(v.clone()));
                self.enforce_tab_limit(window, cx);
                if kind == document_view::Kind::Parquet {
                    self.document_python(&v, cx);
                }
            }
        }
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            let f = t.focus(cx);
            window.focus(&f);
        }
        window.set_window_title(&format!("{} – {} - Litebrisk IDE", self.project_name(), path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
        cx.notify();
        true
    }

    fn document_python(&mut self, v: &Entity<DocumentView>, cx: &mut Context<Self>) {
        let cwd = v.read(cx).path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let python = self.helper_python(&cwd, cx);
        v.update(cx, |v, cx| v.set_python(python, cx));
    }

    fn on_document_event(&mut self, v: Entity<DocumentView>, ev: &DocumentEvent, cx: &mut Context<Self>) {
        match ev {
            DocumentEvent::OpenInSystem => {
                let path = v.read(cx).path.clone();
                self.open_in_system_app(&path, cx);
            }
            DocumentEvent::NeedPython => self.document_python(&v, cx),
            DocumentEvent::OpenLink(url) => {
                self.status = match crate::links::open_url(cx, url) {
                    Ok(()) => i18n::trf("Opening {url}", &[("url", url)]),
                    Err(e) => e,
                };
            }
            DocumentEvent::Status(s) => self.status = s.clone(),
        }
        cx.notify();
    }

    pub(super) fn documents(&self) -> impl Iterator<Item = &Entity<DocumentView>> {
        self.all_tabs().filter_map(|t| match t {
            Tab::Document(v) => Some(v),
            _ => None,
        })
    }
}
