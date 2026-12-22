//! Edit › Paste JSON as Classes…: the JSON on the clipboard as Pydantic models, dataclasses or
//! TypedDicts (scaffold::json_classes), with a preview, put into the file as one undo step.

use super::git_merge_ui::dialog_frame;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, Focusable, KeyDownEvent, Subscription, Window};
use i18n::{tr, trf};
use scaffold::json_classes::{has_datetime_module, insertion, is_python_name, Classes, Model, Options, ReadError, Style};

/// More text than this is no sample of a structure.
const MAX_JSON: usize = 4 << 20;
/// Without an interpreter: what a new project would run on.
const DEFAULT_PYTHON: (u32, u32) = (3, 12);

pub(super) struct JsonDialog {
    target: Entity<Editor>,
    model: Model,
    pub(super) style: Style,
    name: Entity<Editor>,
    preview: Entity<Editor>,
    python: (u32, u32),
    /// Names the file has, and whether `import datetime` is in it.
    taken: Vec<String>,
    datetime_module: bool,
    classes: Option<Classes>,
    error: Option<String>,
    _sub: Subscription,
}

impl JsonDialog {
    pub(super) fn fields(&self) -> [Entity<Editor>; 2] {
        [self.name.clone(), self.preview.clone()]
    }
}

const STYLES: [(Style, &str, &str); 3] =
    [(Style::Pydantic, "json-pydantic", "Pydantic"), (Style::Dataclass, "json-dataclass", "dataclass"), (Style::TypedDict, "json-typeddict", "TypedDict")];

fn python_of(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    Some((parts.next()??, parts.next()??))
}

impl Workspace {
    pub(super) fn open_json_classes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.python_editor(window, cx) else {
            self.status = tr("Paste JSON as Classes works in a Python file").into();
            return;
        };
        if target.read(cx).buffer.read_only {
            return self.show_toast(tr("The file is read-only").into(), true, cx);
        }
        let Some(json) = cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| !t.trim().is_empty()) else {
            return self.show_toast(tr("Copy some JSON first").into(), false, cx);
        };
        if json.len() > MAX_JSON {
            return self.show_toast(tr("The text on the clipboard is too long to make classes from").into(), true, cx);
        }
        let interpreter = self.interpreter(cx);
        let python = interpreter.as_ref().and_then(|i| python_of(&i.version)).unwrap_or(DEFAULT_PYTHON);
        let task = cx.background_executor().spawn(async move {
            let model = Model::read(&json)?;
            let pydantic = interpreter.and_then(|i| run::env::installed::installed(&i.path)).is_some_and(|have| have.contains("pydantic"));
            Ok::<_, ReadError>((model, pydantic))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = task.await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok((model, pydantic)) => this.show_json_classes(target, model, if pydantic { Style::Pydantic } else { Style::Dataclass }, python, window, cx),
                Err(ReadError::NotJson(e)) => this.show_toast(trf("The clipboard has no valid JSON: {error}", &[("error", &e)]), true, cx),
                Err(ReadError::NoObject) => this.show_toast(tr("The JSON has no object to make a class from").into(), true, cx),
            });
        })
        .detach();
    }

    fn show_json_classes(&mut self, target: Entity<Editor>, model: Model, style: Style, python: (u32, u32), window: &mut Window, cx: &mut Context<Self>) {
        let text = target.read(cx).text_string();
        let tree = target.read(cx).tree_copy().or_else(|| super::refactor_ui::parse(&text));
        let taken = tree.as_ref().map(|t| syntax::signature::top_names(t, &text)).unwrap_or_default();
        let datetime_module = tree.as_ref().is_some_and(|t| has_datetime_module(t, &text));
        let mut root = "Root".to_string();
        for i in 2.. {
            if !taken.contains(&root) {
                break;
            }
            root = format!("Root{i}");
        }
        let name = cx.new(|cx| {
            let mut e = Editor::scratch(&root, cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e.buffer.select_all();
            e
        });
        let preview = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.set_language(Some(syntax::Lang::Python));
            e.buffer.read_only = true;
            e
        });
        let sub = cx.observe(&name, |this: &mut Workspace, _, cx| this.json_classes_changed(cx));
        window.focus(&name.read(cx).focus_handle(cx));
        self.json_classes = Some(JsonDialog { target, model, style, name, preview, python, taken, datetime_module, classes: None, error: None, _sub: sub });
        self.json_classes_changed(cx);
    }

    /// The name or the kind changed: write the classes again.
    fn json_classes_changed(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.json_classes.as_mut() else { return };
        let root = d.name.read(cx).text_string().trim().to_string();
        d.error = if !is_python_name(&root) {
            Some(tr("Not a valid class name").into())
        } else if d.taken.contains(&root) {
            Some(trf("'{name}' is already in this file", &[("name", &root)]))
        } else {
            None
        };
        d.classes = d
            .error
            .is_none()
            .then(|| d.model.classes(&Options { style: d.style, root: &root, python: d.python, taken: &d.taken, datetime_module: d.datetime_module }));
        if let Some(c) = &d.classes {
            let text = c.preview();
            d.preview.update(cx, |e, cx| {
                // The field also tells of caret moves.
                if e.text_string() != text {
                    e.buffer.read_only = false;
                    e.replace_all_text(&text, cx);
                    e.buffer.read_only = true;
                }
            });
        }
        cx.notify();
    }

    fn set_json_style(&mut self, style: Style, cx: &mut Context<Self>) {
        if let Some(d) = self.json_classes.as_mut() {
            d.style = style;
        }
        self.json_classes_changed(cx);
    }

    fn close_json_classes(&mut self, insert: bool, window: &mut Window, cx: &mut Context<Self>) {
        if insert {
            // The last key's change may not have been seen yet.
            self.json_classes_changed(cx);
            if self.json_classes.as_ref().is_some_and(|d| d.classes.is_none()) {
                return;
            }
        }
        let Some(d) = self.json_classes.take() else { return };
        if let Some(classes) = d.classes.filter(|_| insert) {
            d.target.update(cx, |e, cx| {
                let text = e.text_string();
                let Some(tree) = e.tree_copy().or_else(|| super::refactor_ui::parse(&text)) else { return };
                let caret = e.buffer.rope().char_to_byte(e.buffer.primary().head);
                e.apply_byte_edits(insertion(&tree, &text, caret, &classes), cx);
            });
        }
        window.focus(&d.target.read(cx).focus_handle(cx));
        cx.notify();
    }

    /// Keys while the dialog is open; the rest go to the focused field.
    pub(super) fn json_classes_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.json_classes.as_ref() else { return false };
        let k = &e.keystroke;
        let in_name = d.name.read(cx).focus_handle(cx).is_focused(window);
        let in_preview = d.preview.read(cx).focus_handle(cx).is_focused(window);
        match k.key.as_str() {
            "enter" if !k.modifiers.modified() => self.close_json_classes(true, window, cx),
            "escape" => self.close_json_classes(false, window, cx),
            "tab" => {
                let next = if in_name { &d.preview } else { &d.name };
                window.focus(&next.read(cx).focus_handle(cx));
                cx.notify();
            }
            "up" | "down" if in_name && !k.modifiers.modified() => {
                let at = STYLES.iter().position(|(s, ..)| *s == d.style).unwrap_or(0);
                let step = if k.key == "down" { 1 } else { STYLES.len() - 1 };
                self.set_json_style(STYLES[(at + step) % STYLES.len()].0, cx);
            }
            _ => return !in_name && !in_preview,
        }
        true
    }

    pub(super) fn render_json_classes(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.json_classes.as_ref()?;
        let focused = |e: &Entity<Editor>| e.read(cx).focus_handle(cx).is_focused(window);
        let name = ui_kit::editor_field(&d.name, "", focused(&d.name), d.error.is_some(), ui_kit::CONTROL_H, cx).w(px(220.));
        let preview_focused = focused(&d.preview);
        let styles = STYLES.map(|(style, id, label)| {
            let on = d.style == style;
            div()
                .id(id)
                .px(px(10.))
                .h(ui_px(ui_kit::COMPACT_H))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!on, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
                .on_click(cx.listener(move |this, _, _, cx| this.set_json_style(style, cx)))
                .child(label)
        });
        let hint = match &d.error {
            Some(e) => (e.clone(), Theme::error()),
            None => (tr("Enter insert · ↑↓ kind of class · Esc cancel").to_string(), Theme::text_dim()),
        };
        let ok = d.classes.is_some();
        let body = dialog_frame("json-classes", 640., tr("Paste JSON as Classes"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(Theme::text_muted()).child(tr("Class name")))
                    .child(name)
                    .child(div().flex().gap(px(2.)).children(styles)),
            )
            .child(
                div()
                    .mt(px(10.))
                    .h(ui_px(320.))
                    .min_h(ui_px(80.))
                    .relative()
                    .border_1()
                    .border_color(if preview_focused { Theme::accent() } else { Theme::divider() })
                    .rounded(px(ui_kit::RADIUS))
                    .overflow_hidden()
                    .child(d.preview.clone()),
            )
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(hint.1).child(hint.0))
                    .child(ui_kit::button("json-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_json_classes(false, w, cx))))
                    .child(
                        ui_kit::button("json-insert", tr("Insert"), ok, true)
                            .when(ok, |b| b.on_click(cx.listener(|this, _, w, cx| this.close_json_classes(true, w, cx)))),
                    ),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}
