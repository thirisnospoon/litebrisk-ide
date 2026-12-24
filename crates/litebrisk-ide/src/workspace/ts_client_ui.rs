//! Generate and Update TypeScript Client: types and fetch functions from an OpenAPI schema
//! into a file of the project, with the change shown first. The files made are remembered,
//! and the page of an API says when one of them is older than the schema.

use super::changes_ui::{Change, Made};
use super::git_merge_ui::dialog_frame;
use super::Workspace;
use crate::api_view::ApiView;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Context, Entity, Focusable, KeyDownEvent, Task, Window};
use http_client::history::masked_url;
use http_client::openapi::{self, ts};
use http_client::Cancel;
use i18n::{tr, trf};
use serde_json::{json, Value};
use std::path::{Component, Path};
use std::rc::Rc;

/// The client files made in this project, newest first.
const STATE_FILE: &str = "ts-client.json";
const MAX_KEPT: usize = 20;

pub(super) struct TsDialog {
    /// A file of the project or an address.
    source: Entity<Editor>,
    file: Entity<Editor>,
    error: Option<String>,
    working: Option<(Task<()>, Cancel)>,
}

impl TsDialog {
    pub(super) fn fields(&self) -> [Entity<Editor>; 2] {
        [self.source.clone(), self.file.clone()]
    }
}

impl Drop for TsDialog {
    fn drop(&mut self) {
        if let Some((_, c)) = &self.working {
            c.cancel();
        }
    }
}

fn text(e: &Entity<Editor>, cx: &App) -> String {
    e.read(cx).text_string().trim().to_string()
}

/// Is it a TypeScript file inside the project, as typed (`web/src/api.ts`)?
fn is_target(name: &str) -> bool {
    let p = Path::new(name);
    name.ends_with(".ts") && !name.ends_with(".d.ts") && p.file_stem().is_some_and(|s| !s.is_empty()) && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// The new text of a client file, None when it has it already. A file that is not a client is
/// not written over.
fn renewed(old: Option<&str>, new: String) -> Result<Option<String>, String> {
    match old {
        Some(t) if ts::source_of(t).is_none() && !t.trim().is_empty() => Err(tr("The file is there and is not a client made here: choose another name").into()),
        Some(t) if t == new => Ok(None),
        _ => Ok(Some(new)),
    }
}

/// Where a client would be looked for: beside the sources of the project's front end.
fn usual_file(files: &[String]) -> String {
    let dirs = files.iter().filter_map(|f| f.strip_suffix("package.json")).filter(|d| d.is_empty() || d.ends_with('/'));
    let dir = dirs.min_by_key(|d| d.matches('/').count()).unwrap_or("");
    let src = format!("{dir}src/");
    let dir = if files.iter().any(|f| f.starts_with(&src)) { &src } else { dir };
    format!("{dir}api-client.ts")
}

impl Workspace {
    fn ts_clients(&self) -> Vec<String> {
        let text = std::fs::read_to_string(project::state_file(&self.root, STATE_FILE)).ok();
        let v: Value = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        v.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).filter(|f| is_target(f)).collect()
    }

    fn keep_ts_client(&mut self, rel: &str) {
        let mut all = self.ts_clients();
        all.retain(|f| f != rel);
        all.insert(0, rel.to_string());
        all.truncate(MAX_KEPT);
        let text = serde_json::to_string_pretty(&json!({ "files": all })).unwrap_or_default();
        let saved = project::create_state_dir(&self.root).and_then(|()| platform::fs::write_atomic(&project::state_file(&self.root, STATE_FILE), text.as_bytes()));
        if let Err(e) = saved {
            self.status = trf("Cannot remember the client's file: {error}", &[("error", &e.to_string())]);
        }
    }

    /// The client made from `from` last, and the source its head names.
    fn ts_client_of(&self, from: Option<&str>, cx: &Context<Self>) -> Option<(String, String)> {
        self.ts_clients().into_iter().find_map(|f| {
            let source = ts::source_of(&self.current_text(&self.root.join(&f), cx))?.to_string();
            from.is_none_or(|from| masked_url(from) == source).then_some((f, source))
        })
    }

    /// The dialog; `go`: the source and the file are known, so work at once.
    pub(super) fn open_ts_client(&mut self, from: Option<String>, go: bool, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.ts_client_of(from.as_deref(), cx);
        let active = || self.active_api(cx).map(|v| v.read(cx).from.clone());
        let source = from.or_else(|| known.as_ref().map(|k| k.1.clone())).or_else(active).unwrap_or_else(|| "http://127.0.0.1:8000".into());
        let file = known.as_ref().map(|k| k.0.clone()).unwrap_or_else(|| usual_file(self.files.as_ref().map_or(&[][..], |l| l.files.as_slice())));
        let mut field = |value: &str| {
            let e = cx.new(|cx| {
                let mut e = Editor::scratch(value, cx);
                e.is_field = true;
                e.buffer.auto_pairs = false;
                e.buffer.select_all();
                e
            });
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            e
        };
        let d = TsDialog { source: field(&source), file: field(&file), error: None, working: None };
        window.focus(&d.source.read(cx).focus_handle(cx));
        self.ts_client = Some(d);
        if go && known.is_some() {
            self.ts_client_go(window, cx);
        }
        cx.notify();
    }

    /// Update TypeScript Client: the one made last, again.
    pub(super) fn update_ts_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_ts_client(None, true, window, cx);
    }

    fn close_ts_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ts_client = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn ts_client_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.ts_client else { return };
        let (from, rel) = (text(&d.source, cx), text(&d.file, cx).replace('\\', "/"));
        if from.is_empty() || !is_target(&rel) {
            return;
        }
        self.save_all(cx);
        let path = self.root.join(&rel);
        let before = path.is_file().then(|| self.current_text(&path, cx));
        let source = self.schema_source(&from);
        let cancel = Cancel::default();
        let (c, old) = (cancel.clone(), before.clone());
        let task = cx.background_executor().spawn(async move {
            let schema = openapi::load(&source, &c)?;
            if schema.operations().is_empty() {
                return Err(tr("The schema has no operations").to_string());
            }
            renewed(old.as_deref(), schema.typescript(&masked_url(&from)))
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let made = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match made {
                    Err(e) => {
                        if let Some(d) = &mut this.ts_client {
                            (d.error, d.working) = (Some(e), None);
                        }
                    }
                    Ok(None) => {
                        this.close_ts_client(window, cx);
                        this.keep_ts_client(&rel);
                        this.show_toast(trf("{file} is up to date", &[("file", &rel)]), false, cx);
                    }
                    Ok(Some(after)) => {
                        this.ts_client = None;
                        let title = if before.is_some() { tr("Update TypeScript Client") } else { tr("Generate TypeScript Client") };
                        let made: Made = Rc::new(move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.keep_ts_client(&rel);
                            this.ts_client_made(cx);
                            this.open_file(&this.root.join(&rel), window, cx);
                        });
                        this.preview_changes(title.into(), vec![Change { path, before, after: Some(after) }], Vec::new(), Some(made), window, cx);
                    }
                }
                cx.notify();
            });
        });
        if let Some(d) = &mut self.ts_client {
            (d.error, d.working) = (None, Some((task, cancel)));
        }
        cx.notify();
    }

    /// The pages say no more that the client is old, or say it of another one.
    fn ts_client_made(&mut self, cx: &mut Context<Self>) {
        let pages: Vec<Entity<ApiView>> = self.api_pages();
        for v in pages {
            self.compare_ts_client(&v, cx);
        }
    }

    /// Tells a page whether the client made from its schema is older than the schema.
    pub(super) fn compare_ts_client(&mut self, v: &Entity<ApiView>, cx: &mut Context<Self>) {
        let from = v.read(cx).from.clone();
        let (Some(schema), Some((file, source))) = (v.read(cx).schema(), self.ts_client_of(Some(&from), cx)) else { return };
        let now = self.current_text(&self.root.join(&file), cx);
        let task = cx.background_executor().spawn(async move { schema.typescript(&source) != now });
        let v = v.downgrade();
        cx.spawn(async move |_, cx| {
            let old = task.await;
            let _ = v.update(cx, |v, cx| {
                v.old_client = old.then_some(file);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ts_client_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.ts_client else { return false };
        let fields = d.fields();
        let at = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        match e.keystroke.key.as_str() {
            "enter" if !e.keystroke.modifiers.modified() => self.ts_client_go(window, cx),
            "escape" => self.close_ts_client(window, cx),
            "tab" => {
                window.focus(&fields[at.map_or(0, |i| 1 - i)].read(cx).focus_handle(cx));
                cx.notify();
            }
            _ => return at.is_none(),
        }
        true
    }

    pub(super) fn render_ts_client(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.ts_client.as_ref()?;
        let good = is_target(&text(&d.file, cx).replace('\\', "/"));
        let ready = good && d.working.is_none() && !text(&d.source, cx).is_empty();
        let row = |label: &'static str, e: &Entity<Editor>, hint: &'static str, bad: bool, cx: &App| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().w(ui_px(90.)).text_color(Theme::text_muted()).child(label))
                .child(ui_kit::editor_field(e, hint, focused, bad, ui_kit::CONTROL_H, cx).flex_1().min_w_0())
        };
        let hint = match &d.error {
            Some(e) => (e.clone(), Theme::error()),
            None if d.working.is_some() => (tr("Reading the schema…").to_string(), Theme::text_muted()),
            None if !good => (tr("The file must be a .ts file inside the project").to_string(), Theme::error()),
            None => (tr("Types and fetch functions without dependencies. The change is shown before it is written.").to_string(), Theme::text_dim()),
        };
        let body = dialog_frame("ts-client-dialog", 640., tr("TypeScript Client"))
            .child(row(tr("Schema"), &d.source, tr("openapi.yaml or http://127.0.0.1:8000"), false, cx))
            .child(row(tr("File"), &d.file, "", !good, cx))
            .child(div().pt(px(10.)).text_size(ui_px(12.)).text_color(hint.1).child(hint.0))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .one_line()
                    .child(ui_kit::button("ts-client-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_ts_client(w, cx))))
                    .child(ui_kit::button("ts-client-go", tr("Preview"), ready, true).when(ready, |b| b.on_click(cx.listener(|this, _, w, cx| this.ts_client_go(w, cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_a_client_may_go_to() {
        for (name, yes) in [("web/src/api.ts", true), ("api.d.ts", false), ("../a.ts", false), ("C:/a.ts", false), (".ts", false), ("a.tsx", false), ("клієнт api.ts", true)] {
            assert_eq!(is_target(name), yes, "{name}");
        }
        let of = |files: &[&str]| usual_file(&files.iter().map(|f| f.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&["a.py"]), "api-client.ts");
        assert_eq!(of(&["web/package.json", "web/src/main.ts", "web/x/package.json"]), "web/src/api-client.ts");
        assert_eq!(of(&["my-package.json", "ui/package.json"]), "ui/api-client.ts");
    }

    #[test]
    fn only_a_client_is_written_over() {
        let schema = "openapi: 3.0.0\npaths: {}\n";
        assert!(renewed(Some("const x = 1;\n"), "new".into()).is_err());
        assert_eq!(renewed(Some(" \n"), "new".into()), Ok(Some("new".into())));
        assert_eq!(renewed(None, schema.into()), Ok(Some(schema.into())));
        let old = "// TypeScript client made by Litebrisk IDE from an OpenAPI schema.\n// Source: a.yaml\n";
        assert_eq!(renewed(Some(old), "new".into()), Ok(Some("new".into())));
        assert_eq!(renewed(Some(old), old.into()), Ok(None));
    }
}
