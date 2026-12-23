//! Alt+Enter › Convert to Enum: the values of a `Literal[...]`, a group of constants, or
//! literals compared with one variable become a class (syntax::enums). A dialog shows the
//! class and every place that would use it; the user picks. One undo step per file.

use super::git_merge_ui::dialog_frame;
use super::problems_ui::Intent;
use super::refactor_ui::pos_of;
use super::{PopupItem, Target, Workspace};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Subscription, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use syntax::{EnumElsewhere, EnumPlan, EnumUse, Lang};

/// Without an interpreter: what a new project would run on.
const DEFAULT_PYTHON: (u32, u32) = (3, 12);
/// Files bigger than this are generated.
const MAX_FILE: u64 = 2 << 20;

struct OtherFile {
    path: PathBuf,
    text: String,
    found: EnumElsewhere,
    chosen: Vec<bool>,
}

pub(super) struct EnumDialog {
    target: Entity<Editor>,
    path: PathBuf,
    /// The file as it was when the places were looked up.
    text: String,
    plan: EnumPlan,
    chosen: Vec<bool>,
    others: Vec<OtherFile>,
    python: (u32, u32),
    name: Entity<Editor>,
    preview: Entity<Editor>,
    taken: Vec<String>,
    error: Option<String>,
    /// (file, use): 0 is the file itself.
    rows: Vec<(usize, usize)>,
    selected: usize,
    list: FocusHandle,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

impl EnumDialog {
    pub(super) fn fields(&self) -> [Entity<Editor>; 2] {
        [self.name.clone(), self.preview.clone()]
    }

    fn row(&self, i: usize) -> Option<(&Path, &str, &EnumUse, bool)> {
        let (file, k) = *self.rows.get(i)?;
        Some(match file.checked_sub(1) {
            None => (&self.path, &self.text, &self.plan.uses[k], self.chosen[k]),
            Some(f) => {
                let o = &self.others[f];
                (&o.path, &o.text, &o.found.uses[k], o.chosen[k])
            }
        })
    }

    fn toggle(&mut self, i: usize) {
        let Some(&(file, k)) = self.rows.get(i) else { return };
        let list = match file.checked_sub(1) {
            None => &mut self.chosen,
            Some(f) => &mut self.others[f].chosen,
        };
        list[k] = !list[k];
    }

    fn class_name(&self, cx: &gpui::App) -> String {
        self.name.read(cx).text_string().trim().to_string()
    }

    /// The edits of every file. `project` tells the project's own packages from others.
    fn edits(&self, name: &str, project: &dyn Fn(&str) -> bool) -> Vec<lsp::FileEdits> {
        let mut kept = BTreeSet::new();
        let mut out = Vec::new();
        let positions = |text: &str, edits: Vec<(std::ops::Range<usize>, String)>| {
            edits.into_iter().map(|(r, content)| lint::Edit { start: pos_of(text, r.start), end: pos_of(text, r.end), content }).collect::<Vec<_>>()
        };
        for o in &self.others {
            let (edits, needs) = o.found.edits(&self.plan, name, &o.chosen);
            kept.extend(needs);
            if !edits.is_empty() {
                out.push((o.path.clone(), positions(&o.text, edits)));
            }
        }
        let import = self.plan.import(self.python);
        let import = (!is_imported(&self.text, &import)).then(|| index::imports::place(&self.text, &import, project));
        let edits = self.plan.edits(&self.text, name, self.python, import, &self.chosen, &kept);
        out.insert(0, (self.path.clone(), positions(&self.text, edits)));
        out
    }

    /// What the user has to know: values that leave the program.
    fn warning(&self) -> Option<String> {
        if let Some((at, call)) = self.plan.leaving.first() {
            let line = pos_of(&self.text, *at).line + 1;
            return Some(trf("Line {line}: the variable itself goes to {call}. Check that an Enum may arrive there", &[("line", &line.to_string()), ("call", call)]));
        }
        let all = self.plan.uses.iter().chain(self.others.iter().flat_map(|o| &o.found.uses));
        let call = all.filter_map(|u| u.leaves.as_ref()).next()?;
        Some(trf("Values that leave the program, as in {call}, are written with .value", &[("call", call)]))
    }
}

/// `from enum import StrEnum` is in the text, alone or with other names.
fn is_imported(text: &str, import: &str) -> bool {
    let (from, name) = import.split_once(" import ").unwrap_or((import, ""));
    text.lines().filter_map(|l| l.strip_prefix(from)?.trim_start().strip_prefix("import ")).any(|names| {
        names.split('#').next().unwrap_or_default().split(',').any(|n| n.trim().trim_matches(['(', ')']).trim() == name)
    })
}

/// Whether `module`, as a file of the project writes it, is `target` (a dotted name). `here` is
/// the file's own dotted name, `package` says that it is an `__init__.py`.
fn is_module(module: &str, target: &str, here: Option<&str>, package: bool) -> bool {
    let dots = module.chars().take_while(|c| *c == '.').count();
    if dots == 0 {
        return module == target;
    }
    let Some(here) = here else { return false };
    let mut parts: Vec<&str> = here.split('.').collect();
    for _ in 0..dots - usize::from(package) {
        if parts.pop().is_none() {
            return false;
        }
    }
    parts.extend(module[dots..].split('.').filter(|p| !p.is_empty()));
    parts.join(".") == target
}

fn search(root: &Path, target: &Path, plan: &EnumPlan, files: Vec<(PathBuf, Option<String>)>) -> Vec<OtherFile> {
    let Some(module) = lsp::module_name(root, target) else { return Vec::new() };
    let mut out = Vec::new();
    for (path, open) in files.into_iter().filter(|(p, _)| p != target) {
        let read = || {
            let small = std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_FILE);
            small.then(|| std::fs::read_to_string(&path).ok()).flatten().map(|t| t.replace("\r\n", "\n"))
        };
        let Some(text) = open.or_else(read) else { continue };
        if !plan.values.iter().filter_map(|v| v.constant.as_ref()).any(|c| text.contains(c.as_str())) {
            continue;
        }
        let Some(tree) = syntax::parse_full(Lang::Python, &text, None) else { continue };
        let here = lsp::module_name(root, &path);
        let package = path.file_stem().is_some_and(|s| s == "__init__");
        if let Some(found) = syntax::enum_elsewhere(&tree, &text, plan, &|m| is_module(m, &module, here.as_deref(), package)) {
            let chosen = vec![true; found.uses.len()];
            out.push(OtherFile { path, text, found, chosen });
        }
    }
    out
}

impl Workspace {
    pub(super) fn enum_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        let e = ed.read(cx);
        let (Some(tree), Some(_), false) = (e.tree_copy(), &e.path, e.buffer.read_only) else { return Vec::new() };
        let byte = e.buffer.rope().char_to_byte(e.buffer.primary().head);
        let Some(plan) = syntax::enum_plan(&tree, &e.text_string(), byte) else { return Vec::new() };
        let values: Vec<&str> = plan.values.iter().take(4).map(|v| v.code.as_str()).collect();
        let more = if plan.values.len() > values.len() { ", …" } else { "" };
        vec![PopupItem {
            label: tr("Convert to Enum...").into(),
            detail: format!("{}{more}", values.join(", ")),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::MakeEnum(byte))),
        }]
    }

    pub(super) fn open_enum_dialog(&mut self, target: Entity<Editor>, byte: usize, window: &mut Window, cx: &mut Context<Self>) {
        let e = target.read(cx);
        let (Some(path), Some(tree), text) = (e.path.clone(), e.tree_copy(), e.text_string()) else { return };
        let version = self.interpreter(cx).map(|i| i.version).unwrap_or_default();
        let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
        let python = parts.next().flatten().zip(parts.next().flatten()).unwrap_or(DEFAULT_PYTHON);
        let open: std::collections::HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        let files: Vec<_> = self.project_python_files(&self.root).into_iter().map(|p| (open.get(&p).cloned(), p)).map(|(t, p)| (p, t)).collect();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let plan = syntax::enum_plan(&tree, &text, byte)?;
            let others = if plan.values.iter().any(|v| v.constant.is_some()) { search(&root, &path, &plan, files) } else { Vec::new() };
            let taken = syntax::signature::top_names(&tree, &text);
            Some((plan, others, taken, path, text))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some((plan, others, taken, path, text)) = task.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let mut name = plan.name.clone();
                for i in 2.. {
                    if plan.name_fixed || !taken.contains(&name) {
                        break;
                    }
                    name = format!("{}{i}", plan.name);
                }
                let field = cx.new(|cx| {
                    let mut e = Editor::scratch(&name, cx);
                    e.buffer.auto_pairs = false;
                    e.is_field = true;
                    e.buffer.read_only = plan.name_fixed;
                    e.buffer.select_all();
                    e
                });
                let preview = cx.new(|cx| {
                    let mut e = Editor::scratch("", cx);
                    e.set_language(Some(Lang::Python));
                    e.buffer.read_only = true;
                    e
                });
                let sub = cx.observe(&field, |this: &mut Workspace, _, cx| this.enum_changed(cx));
                window.focus(&field.read(cx).focus_handle(cx));
                let own = (0..plan.uses.len()).map(|k| (0, k));
                let rows = own.chain(others.iter().enumerate().flat_map(|(f, o)| (0..o.found.uses.len()).map(move |k| (f + 1, k)))).collect();
                this.enum_dialog = Some(EnumDialog {
                    target,
                    path,
                    text,
                    chosen: vec![true; plan.uses.len()],
                    plan,
                    others,
                    python,
                    name: field,
                    preview,
                    taken,
                    error: None,
                    rows,
                    selected: 0,
                    list: cx.focus_handle(),
                    scroll: UniformListScrollHandle::new(),
                    _sub: sub,
                });
                this.enum_changed(cx);
            });
        })
        .detach();
    }

    fn enum_changed(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.enum_dialog.as_mut() else { return };
        let name = d.class_name(cx);
        d.error = if !syntax::classes::is_identifier(&name) {
            Some(tr("Not a valid class name").into())
        } else if d.taken.contains(&name) && !d.plan.name_fixed {
            Some(trf("'{name}' is already in this file", &[("name", &name)]))
        } else {
            None
        };
        if d.error.is_none() {
            let class = d.plan.class(&name, d.python);
            d.preview.update(cx, |e, cx| {
                if e.text_string() != class {
                    e.buffer.read_only = false;
                    e.replace_all_text(&class, cx);
                    e.buffer.read_only = true;
                }
            });
        }
        cx.notify();
    }

    fn close_enum_dialog(&mut self, convert: bool, window: &mut Window, cx: &mut Context<Self>) {
        if convert {
            // The last key's change may not have been seen yet.
            self.enum_changed(cx);
            if self.enum_dialog.as_ref().is_some_and(|d| d.error.is_some()) {
                return;
            }
        }
        let Some(d) = self.enum_dialog.take() else { return };
        window.focus(&d.target.read(cx).focus_handle(cx));
        if convert {
            // A file that changed on the disk meanwhile: the places are not where they were.
            let now = |path: &Path| match self.editors().find(|e| e.read(cx).path.as_deref() == Some(path)) {
                Some(e) => Some(e.read(cx).text_string()),
                None => std::fs::read_to_string(path).ok().map(|t| t.replace("\r\n", "\n")),
            };
            let all = std::iter::once((&d.path, &d.text)).chain(d.others.iter().map(|o| (&o.path, &o.text)));
            if let Some((path, _)) = all.into_iter().find(|(p, t)| now(p).as_ref() != Some(t)) {
                let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                return self.show_toast(trf("{file} changed meanwhile: nothing was converted", &[("file", &file)]), true, cx);
            }
            let name = d.class_name(cx);
            let edits = d.edits(&name, &|top| self.first_party(top));
            let files = edits.len();
            let (count, failed) = self.apply_file_edits(edits, cx);
            if failed.is_empty() {
                self.status = trf("Created {name}: {n} changes in {files} files", &[("name", &name), ("n", &count.to_string()), ("files", &files.to_string())]);
            } else {
                self.show_toast(trf("Could not write: {files}", &[("files", &failed.join("; "))]), true, cx);
            }
        }
        cx.notify();
    }

    /// Keys while the dialog is open; the rest go to the focused field.
    pub(super) fn enum_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.enum_dialog.as_mut() else { return false };
        let k = &e.keystroke;
        let in_list = d.list.is_focused(window);
        let in_name = d.name.read(cx).focus_handle(cx).is_focused(window);
        match k.key.as_str() {
            "enter" if !k.modifiers.modified() => self.close_enum_dialog(true, window, cx),
            "escape" => self.close_enum_dialog(false, window, cx),
            "tab" => {
                let next = if in_list { d.name.read(cx).focus_handle(cx) } else { d.list.clone() };
                window.focus(&next);
            }
            "up" | "down" if in_list => {
                let last = d.rows.len().saturating_sub(1);
                d.selected = if k.key == "up" { d.selected.saturating_sub(1) } else { (d.selected + 1).min(last) };
                d.scroll.scroll_to_item(d.selected, gpui::ScrollStrategy::Center);
            }
            "space" if in_list => {
                d.toggle(d.selected);
            }
            _ => return !in_name,
        }
        cx.notify();
        true
    }

    pub(super) fn render_enum_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.enum_dialog.as_ref()?;
        let name_focused = d.name.read(cx).focus_handle(cx).is_focused(window);
        let name = ui_kit::editor_field(&d.name, "", name_focused, d.error.is_some(), ui_kit::CONTROL_H, cx).w(px(240.));
        let frame = |focused: bool| {
            div().relative().border_1().border_color(if focused { Theme::accent() } else { Theme::divider() }).rounded(px(ui_kit::RADIUS)).overflow_hidden()
        };
        let n = d.rows.len();
        let list = uniform_list(
            "enum-uses",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let Some(d) = this.enum_dialog.as_ref() else { return Vec::new() };
                let focused = d.list.is_focused(window);
                range.map(|i| this.render_enum_row(d, i, focused, cx)).collect()
            }),
        );
        let chosen = d.chosen.iter().chain(d.others.iter().flat_map(|o| &o.chosen)).filter(|c| **c).count();
        let title = trf("Usages to replace: {n} of {all}", &[("n", &chosen.to_string()), ("all", &n.to_string())]);
        let (hint, color) = match (&d.error, d.warning()) {
            (Some(e), _) => (e.clone(), Theme::error()),
            (_, Some(w)) => (w, Theme::hues().amber),
            _ => (tr("Enter convert · Tab usages · Space on or off · Esc cancel").to_string(), Theme::text_dim()),
        };
        let ok = d.error.is_none();
        let lines = d.plan.class("X", d.python).lines().count() as f32;
        let body = dialog_frame("enum-dialog", 680., tr("Convert to Enum"))
            .child(div().flex().items_center().gap(px(8.)).child(div().text_color(Theme::text_muted()).child(tr("Class name"))).child(name))
            .child(frame(false).mt(px(10.)).h(ui_px((lines * 20. + 12.).clamp(72., 150.))).min_h(ui_px(60.)).child(d.preview.clone()))
            .child(div().mt(px(8.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(title))
            .when(n > 0, |b| {
                b.child(
                    frame(d.list.is_focused(window))
                        .track_focus(&d.list)
                        .mt(px(4.))
                        .h(ui_px((n as f32 * 22. + 2.).min(180.)))
                        .min_h(ui_px(24.))
                        .child(list.track_scroll(d.scroll.clone()).size_full()),
                )
            })
            .child(div().pt(px(10.)).text_size(ui_px(11.5)).text_color(color).child(hint))
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui_kit::button("enum-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_enum_dialog(false, w, cx))))
                    .child(ui_kit::button("enum-ok", tr("Convert"), ok, true).when(ok, |b| b.on_click(cx.listener(|this, _, w, cx| this.close_enum_dialog(true, w, cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }

    fn render_enum_row(&self, d: &EnumDialog, i: usize, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some((path, text, u, on)) = d.row(i) else { return div().into_any_element() };
        let line = pos_of(text, u.range.start).line + 1;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let selected = focused && d.selected == i;
        div()
            .id(("enum-use", i))
            .h(ui_px(22.))
            .w_full()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .when(selected, |r| r.bg(Theme::selection_row()))
            .when(!selected, |r| r.hover(|s| s.bg(Theme::hover_row())))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(d) = this.enum_dialog.as_mut() {
                    window.focus(&d.list);
                    d.selected = i;
                    d.toggle(i);
                }
                cx.notify();
            }))
            .child(ui_kit::checkbox(("enum-check", i), on, false, "", "").flex_shrink_0())
            .child(div().flex_shrink_0().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(format!("{file}:{line}")))
            .child(div().flex_1().min_w_0().one_line().font_family(mono_font()).text_size(ui_px(12.)).child(syntax::line_at(text, u.range.start).to_string()))
            .children(u.leaves.as_ref().map(|c| div().flex_shrink_0().text_size(ui_px(12.)).text_color(Theme::hues().amber).child(format!("→ {c}"))))
            .into_any_element()
    }

    /// Smoke tests: the open dialog's class name, and how many uses it has.
    #[cfg(feature = "smoke")]
    pub(super) fn enum_dialog_for_smoke(&self, cx: &gpui::App) -> Option<(String, usize)> {
        self.enum_dialog.as_ref().map(|d| (d.class_name(cx), d.rows.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_as_written() {
        let is = |m: &str, here: &str, package| is_module(m, "pkg.consts", Some(here), package);
        assert!(is("pkg.consts", "x", false));
        assert!(is(".consts", "pkg.views", false));
        assert!(is(".consts", "pkg", true));
        assert!(is("..consts", "pkg.sub.views", false));
        assert!(is("..consts", "pkg.sub", true));
        assert!(!is(".consts", "other.views", false));
        assert!(!is("...consts", "a", false));
        assert!(!is_module(".consts", "pkg.consts", None, false));
    }

    #[test]
    fn imports_that_are_there() {
        let has = |t: &str| is_imported(t, "from enum import StrEnum");
        assert!(has("from enum import Enum, StrEnum  # x\n"));
        assert!(!has("from enum import Enum\n") && !has("") && !has("# from enum import StrEnum\n"));
    }

    #[test]
    fn uses_across_files() {
        let root = std::env::temp_dir().join(format!("litebrisk-enum-Проєкт 1-{}", std::process::id()));
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        let target = root.join("pkg/consts.py");
        let text = "S_NEW = \"new\"\nS_OLD = \"old\"\n";
        std::fs::write(&target, text).unwrap();
        std::fs::write(root.join("pkg/a.py"), "from .consts import S_NEW\r\nx = S_NEW\r\n").unwrap();
        std::fs::write(root.join("b.py"), "S_NEW = 1\n").unwrap();
        let tree = syntax::parse_full(Lang::Python, text, None).unwrap();
        let plan = syntax::enum_plan(&tree, text, 0).unwrap();
        let files = ["pkg/consts.py", "pkg/a.py", "b.py", "gone.py"].map(|f| (root.join(f), None)).into_iter().chain([(root.join("c.py"), Some("from pkg import consts\nconsts.S_OLD\n".to_string()))]);
        let found = search(&root, &target, &plan, files.collect());
        assert_eq!(found.iter().map(|f| (f.path.file_name().unwrap().to_str().unwrap(), f.found.uses.len())).collect::<Vec<_>>(), [("a.py", 1), ("c.py", 1)]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
