//! Refactorings across files: Safe Delete (Alt+Delete), Change Signature
//! (Ctrl+F6), Move (F6) of a top-level function or class, Introduce Parameter (Ctrl+Alt+P),
//! Introduce Field (Ctrl+Alt+F) and Refactor This (Ctrl+Alt+Shift+T). ty finds the usages,
//! the syntax tree says what to change. Each file changes as one undo step, and Local History
//! keeps every file as it was before.

use super::class_refactor_ui::ClassOp;
use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity, Window};
use i18n::{mark, tr, trf};
use keymap::Action;
use lint::{Edit, Pos};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use syntax::signature::{self as sig, Definition};

#[derive(Default)]
pub(super) struct Refactor {
    /// Change Signature: the function's file and definition, while the popup is open.
    sig: Option<(PathBuf, Definition)>,
    /// Move: the same for the function or class to move.
    mv: Option<(PathBuf, Definition)>,
    /// A class refactoring's class, while its popup is open.
    pub(super) class: Option<super::class_refactor_ui::ClassJob>,
}

/// A usage for the Find window: file, line, columns.
pub(super) type Usage = (PathBuf, usize, Range<usize>);

pub(super) fn pos_of(text: &str, b: usize) -> Pos {
    let b = b.min(text.len());
    let start = text[..b].rfind('\n').map_or(0, |i| i + 1);
    Pos { line: text[..b].matches('\n').count(), col: text[start..b].chars().count() }
}

pub(super) fn byte_of(text: &str, p: Pos) -> Option<usize> {
    let mut start = 0;
    for _ in 0..p.line {
        start += text[start..].find('\n')? + 1;
    }
    let line = &text[start..];
    let end = line.find('\n').unwrap_or(line.len());
    Some(start + line[..end].char_indices().nth(p.col).map_or(end, |(i, _)| i))
}

pub(super) fn parse(text: &str) -> Option<syntax::Tree> {
    syntax::parse_full(syntax::Lang::Python, text, None)
}

pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().replace('/', "\\").eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
}

/// Byte edits applied to a copy of `text` (the last first); overlapping ones are dropped.
pub(super) fn apply_bytes(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let mut kept: Vec<(Range<usize>, String)> = Vec::new();
    for e in edits {
        if kept.last().is_none_or(|k| k.0.end <= e.0.start) {
            kept.push(e);
        }
    }
    let mut out = text.to_string();
    for (r, s) in kept.into_iter().rev() {
        out.replace_range(r, &s);
    }
    out
}

/// One edit turning `old` into `new`: the part between their common start and end.
pub(super) fn diff_edit(old: &str, new: &str) -> Option<Edit> {
    if old == new {
        return None;
    }
    let mut a = old.bytes().zip(new.bytes()).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(a) || !new.is_char_boundary(a) {
        a -= 1;
    }
    let mut z = old[a..].bytes().rev().zip(new[a..].bytes().rev()).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(old.len() - z) || !new.is_char_boundary(new.len() - z) {
        z -= 1;
    }
    Some(Edit { start: pos_of(old, a), end: pos_of(old, old.len() - z), content: new[a..new.len() - z].to_string() })
}

/// New import lines that start a module's imports: two blank lines before the code after them.
pub(super) fn with_gap(mut lines: String, first: bool, after: &str) -> String {
    if first && !after.is_empty() && !after.starts_with('\n') {
        lines.push_str("\n\n");
    }
    lines
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace("( ", "(").replace(" )", ")").trim_end_matches(',').to_string()
}

/// "1 usage" / "3 usages": `one` and `many` are the keys, `{n}` the count.
pub(super) fn plural(n: usize, one: &str, many: &str) -> String {
    trf(if n == 1 { one } else { many }, &[("n", &n.to_string())])
}

impl Workspace {
    pub(super) fn python_editor(&self, window: &Window, cx: &gpui::App) -> Option<Entity<Editor>> {
        self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()).filter(|e| e.read(cx).is_python())
    }

    /// A file's text: the open editor's (with unsaved changes), else the disk's.
    pub(super) fn file_text(&self, path: &Path, cx: &gpui::App) -> Option<String> {
        if let Some(e) = self.editors().find(|e| e.read(cx).path.as_deref().is_some_and(|p| same_file(p, path))) {
            return Some(e.read(cx).text_string());
        }
        std::fs::read_to_string(path).ok().map(|t| t.replace("\r\n", "\n"))
    }

    /// The `def` or `class` at the caret, with its file and the editor's text.
    fn definition_here(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<(PathBuf, String, Definition)> {
        let e = ed.read(cx);
        let path = e.path.clone()?;
        let text = e.text_string();
        let tree = e.tree_copy().or_else(|| parse(&text))?;
        let byte = e.buffer.rope().char_to_byte(e.buffer.primary().head);
        let d = sig::definition_at(&tree, &text, byte)?;
        Some((path, text, d))
    }

    /// Alt+Delete, Ctrl+F6, F6, Ctrl+Alt+P, Ctrl+Alt+F and Ctrl+Alt+Shift+T. False when the
    /// action is not one of them here (F6 in the Project view moves the file).
    pub(super) fn refactor_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::SafeDelete if self.tree_focus.is_focused(window) => return self.file_action(Action::DeleteElement, window, cx),
            Action::SafeDelete => self.safe_delete(window, cx),
            Action::ChangeSignature => self.change_signature(window, cx),
            Action::Move if self.python_editor(window, cx).is_some() && !self.tree_focus.is_focused(window) => self.move_symbol(window, cx),
            Action::IntroduceParameter => self.introduce(false, window, cx),
            Action::IntroduceField => self.introduce(true, window, cx),
            Action::RefactorThis => self.refactor_this(window, cx),
            Action::PullMembersUp => self.class_refactor(ClassOp::PullUp, window, cx),
            Action::PushMembersDown => self.class_refactor(ClassOp::PushDown, window, cx),
            Action::ExtractSuperclass => self.class_refactor(ClassOp::ExtractSuperclass, window, cx),
            Action::CopyClass => self.class_refactor(ClassOp::Copy, window, cx),
            // F5 on a class in the editor copies the class, as F5 elsewhere copies the file.
            Action::CopyElement if !self.tree_focus.is_focused(window) && self.caret_in_class(window, cx) => self.class_refactor(ClassOp::Copy, window, cx),
            _ => return false,
        }
        true
    }

    fn refactor_this(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const ALL: &[Action] = &[
            Action::Rename,
            Action::ChangeSignature,
            Action::Move,
            Action::CopyClass,
            Action::PullMembersUp,
            Action::PushMembersDown,
            Action::ExtractSuperclass,
            Action::SafeDelete,
            Action::ExtractVariable,
            Action::ExtractConstant,
            Action::ExtractMethod,
            Action::IntroduceParameter,
            Action::IntroduceField,
            Action::Inline,
        ];
        if self.python_editor(window, cx).is_none() {
            self.status = tr("Refactor This works in Python files").into();
            return;
        }
        let km = self.resolver.keymap();
        self.problems.intents = ALL
            .iter()
            .map(|&a| PopupItem {
                label: tr(a.info().title).to_string(),
                detail: String::new(),
                hint: km.shortcut_label(a).unwrap_or_default(),
                target: Target::Action(a),
            })
            .collect();
        self.problems.intents_title = Some(tr("Refactor This"));
        self.open_popup(PopupKind::Intentions);
    }

    // --- Safe Delete --------------------------------------------------------------------

    fn safe_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.python_editor(window, cx) else {
            self.status = tr("Safe Delete works on Python functions and classes").into();
            return;
        };
        let Some((path, text, d)) = self.definition_here(&ed, cx) else {
            self.status = tr("Safe Delete: put the caret on a function or class").into();
            return;
        };
        let Some((ty, _, _)) = self.ty_at_caret(&ed, cx) else { return self.no_ty(tr("Safe Delete")) };
        let fut = ty.references(&path, pos_of(&text, d.name_range.start));
        self.status = trf("Looking for usages of '{name}'…", &[("name", &d.name)]);
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let locs = match res {
                    Ok(l) => l,
                    Err(e) => {
                        this.status = format!("ty: {e}");
                        cx.notify();
                        return;
                    }
                };
                // Usages outside the definition itself (its name, recursive calls).
                let usages: Vec<Usage> = locs
                    .into_iter()
                    .filter(|l| !(same_file(&l.path, &path) && byte_of(&text, l.start).is_some_and(|b| d.range.contains(&b))))
                    .map(|l| {
                        let end = if l.end.line == l.start.line { l.end.col } else { l.start.col + d.name.chars().count() };
                        (l.path, l.start.line, l.start.col..end)
                    })
                    .collect();
                let cut = sig::removal_range(&text, d.range.clone());
                if usages.is_empty() {
                    if ed.read(cx).text_string() != text {
                        this.status = tr("Safe Delete: the file changed meanwhile; try again").into();
                    } else {
                        ed.update(cx, |e, cx| e.apply_byte_edits(vec![(cut, String::new())], cx));
                        let done = if d.class { mark("Deleted class '{name}': no usages") } else { mark("Deleted function '{name}': no usages") };
                        this.status = trf(done, &[("name", &d.name)]);
                    }
                } else {
                    let n = usages.len();
                    let item = |label: String, intent: Intent| PopupItem {
                        label,
                        detail: String::new(),
                        hint: String::new(),
                        target: Target::Intention(Box::new(intent)),
                    };
                    let found = plural(n, mark("{n} usage"), mark("{n} usages"));
                    let anyway = if d.class {
                        mark("Delete anyway ({usages} left without the class)")
                    } else {
                        mark("Delete anyway ({usages} left without the function)")
                    };
                    this.problems.intents = vec![
                        item(trf("View {usages}", &[("usages", &found)]), Intent::ShowUsages(trf("Usages of '{name}'", &[("name", &d.name)]), usages)),
                        item(trf(anyway, &[("usages", &found)]), Intent::Edits(vec![(cut, String::new())])),
                    ];
                    this.problems.intents_title = Some(tr("Safe Delete: usages found"));
                    this.status = trf("'{name}' has {usages}", &[("name", &d.name), ("usages", &found)]);
                    this.open_popup(PopupKind::Intentions);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Change Signature ---------------------------------------------------------------

    fn change_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.python_editor(window, cx).and_then(|ed| self.definition_here(&ed, cx));
        let Some((path, text, d)) = here.filter(|h| !h.2.class && h.2.params_range.is_some()) else {
            self.status = tr("Change Signature: put the caret on a function").into();
            return;
        };
        let current = one_line(&text[d.params_range.clone().unwrap_or_default()]);
        self.refactor.sig = Some((path, d));
        self.open_popup(PopupKind::Signature);
        if let Some(pp) = self.popup.as_mut() {
            pp.query = current;
        }
        self.refresh_popup();
    }

    pub(super) fn signature_items(&self, q: &str) -> Vec<PopupItem> {
        let Some((_, d)) = &self.refactor.sig else { return Vec::new() };
        let note = |label: String| PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Note };
        let q = q.trim();
        match sig::parse_signature(q) {
            Err(e) => vec![note(trf("Not a parameter list: {e}", &[("e", &e.to_string())]))],
            Ok(new) => {
                match sig::rename_problems(&d.params, &new.renames).or_else(|| sig::signature_problems(&sig::renamed(&d.params, &new.renames), &new.params)) {
                    Some(p) => vec![note(trf("Cannot change: {problem}", &[("problem", &p.to_string())]))],
                    None => {
                        let renames: Vec<String> = new.renames.iter().map(|(o, n)| format!("{o} → {n}")).collect();
                        let detail = match renames.is_empty() {
                            true => tr("and update the calls; 'old as new' renames a parameter").into(),
                            false => trf("rename {renames} and update the calls", &[("renames", &renames.join(", "))]),
                        };
                        vec![PopupItem {
                            label: format!("def {}({})", d.name, new.text.trim()),
                            detail,
                            hint: "Enter".into(),
                            target: Target::Intention(Box::new(Intent::ChangeSignature(q.to_string()))),
                        }]
                    }
                }
            }
        }
    }

    pub(super) fn apply_signature(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, d)) = self.refactor.sig.take() else { return };
        let (Ok(new), Some(params_range)) = (sig::parse_signature(&q), d.params_range.clone()) else { return };
        let old_params = sig::renamed(&d.params, &new.renames);
        let Some(ed) = self.editors().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())).cloned() else { return };
        let text = ed.read(cx).text_string();
        if text.get(d.name_range.clone()) != Some(d.name.as_str()) {
            self.status = tr("Change Signature: the file changed; start again").into();
            return;
        }
        // The parameters renamed in the body first: a recursive call's arguments then use the
        // new names too.
        let body = match parse(&text).map(|t| sig::rename_in_body(&t, &text, d.name_range.start, &new.renames)) {
            Some(Ok(e)) => e,
            Some(Err(e)) => {
                self.status = trf("Change Signature: {e}", &[("e", &e.to_string())]);
                return;
            }
            None => Vec::new(),
        };
        let Some((ty, _, _)) = self.ty_at_caret(&ed, cx) else { return self.no_ty(tr("Change Signature")) };
        let fut = ty.references(&path, pos_of(&text, d.name_range.start));
        self.status = trf("Changing the signature of '{name}'…", &[("name", &d.name)]);
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let locs = match res {
                    Ok(l) => l,
                    Err(e) => {
                        this.status = format!("ty: {e}");
                        cx.notify();
                        return;
                    }
                };
                let mut by_file: BTreeMap<PathBuf, Vec<Pos>> = BTreeMap::new();
                by_file.entry(path.clone()).or_default();
                for l in locs {
                    let key = if same_file(&l.path, &path) { path.clone() } else { l.path };
                    by_file.entry(key).or_default().push(l.start);
                }
                let (mut files, mut calls, mut skipped) = (Vec::new(), 0, Vec::new());
                for (file, at) in by_file {
                    let Some(original) = this.file_text(&file, cx) else { continue };
                    // In the function's own file the body renames come first; the usages
                    // (function names, untouched by them) move by what precedes them.
                    let own = file == path;
                    let t = if own { apply_bytes(&original, body.clone()) } else { original.clone() };
                    let shift = |b: usize| -> usize {
                        let grow: isize = body.iter().filter(|(r, _)| own && r.end <= b).map(|(r, v)| v.len() as isize - r.len() as isize).sum();
                        (b as isize + grow) as usize
                    };
                    let Some(tree) = parse(&t) else { continue };
                    let mut edits = Vec::new();
                    for p in at {
                        let Some(call) = byte_of(&original, p).map(shift).and_then(|b| sig::call_at(&tree, &t, b)) else { continue };
                        let call = sig::call_renamed(&call, &new.renames);
                        let skip_self = d.method && call.through_attribute && d.params.first().is_some_and(|p| p.name == "self" || p.name == "cls");
                        match sig::rewrite_args(&old_params, &new.params, &call, skip_self) {
                            Ok(args) if t[call.args_range.clone()] != args => {
                                calls += 1;
                                edits.push((call.args_range.clone(), args));
                            }
                            Ok(_) => {}
                            Err(e) => skipped.push(format!("{}:{} {e}", file.file_name().map(|f| f.to_string_lossy()).unwrap_or_default(), p.line + 1)),
                        }
                    }
                    if own {
                        edits.push((params_range.clone(), new.text.clone()));
                    }
                    if let Some(e) = diff_edit(&original, &apply_bytes(&t, edits)) {
                        files.push((file, vec![e]));
                    }
                }
                let (_, failed) = this.apply_file_edits(files, cx);
                let mut s = trf(
                    "Changed the signature of '{name}': {calls} updated",
                    &[("name", &d.name), ("calls", &plural(calls, mark("{n} call"), mark("{n} calls")))],
                );
                if !new.renames.is_empty() {
                    s.push_str(&trf(", {params} renamed", &[("params", &plural(new.renames.len(), mark("{n} parameter"), mark("{n} parameters")))]));
                }
                if !skipped.is_empty() {
                    s.push_str(&trf("; not updated: {calls}", &[("calls", &skipped.join(", "))]));
                }
                if !failed.is_empty() {
                    s.push_str(&trf("; could not write: {files}", &[("files", &failed.join("; "))]));
                }
                this.status = s;
                cx.notify();
            });
        })
        .detach();
    }

    // --- Move ---------------------------------------------------------------------------

    /// The dotted module name of a project file (`pkg/util.py` → `pkg.util`; a `src/` layout
    /// without `src/__init__.py` drops `src`).
    pub(super) fn module_name(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let mut parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
        if parts.len() > 1 && parts[0] == "src" && !self.root.join("src").join("__init__.py").exists() {
            parts.remove(0);
        }
        let last = parts.pop()?;
        let stem = last.strip_suffix(".py").or_else(|| last.strip_suffix(".pyi"))?;
        if stem != "__init__" {
            parts.push(stem.to_string());
        }
        (!parts.is_empty()).then(|| parts.join("."))
    }

    fn move_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.python_editor(window, cx).and_then(|ed| self.definition_here(&ed, cx));
        let Some((path, _, d)) = here.filter(|h| h.2.top_level) else {
            self.status = tr("Move: put the caret on a top-level function or class").into();
            return;
        };
        let rel = path.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        self.refactor.mv = Some((path, d));
        self.open_popup(PopupKind::MoveTo);
        if let Some(pp) = self.popup.as_mut() {
            pp.query = rel;
        }
        self.refresh_popup();
    }

    pub(super) fn move_items(&self, q: &str) -> Vec<PopupItem> {
        let Some((src, d)) = &self.refactor.mv else { return Vec::new() };
        let note = |label: String| PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Note };
        let q = q.trim().trim_start_matches(['/', '\\']).replace('\\', "/");
        let target = self.root.join(&q);
        if !q.ends_with(".py") {
            return vec![note(tr("The target module: a .py file in the project").into())];
        }
        if same_file(&target, src) {
            return vec![note(trf("'{name}' is already in {path}", &[("name", &d.name), ("path", &q)]))];
        }
        if self.module_name(&target).is_none() {
            return vec![note(tr("Not a module of the project").into())];
        }
        let detail = if target.exists() { tr("existing module, imports updated") } else { tr("new module, imports updated") };
        let label = if d.class { mark("Move class '{name}' to {path}") } else { mark("Move function '{name}' to {path}") };
        vec![PopupItem {
            label: trf(label, &[("name", &d.name), ("path", &q)]),
            detail: detail.into(),
            hint: "Enter".into(),
            target: Target::Intention(Box::new(Intent::MoveTo(q))),
        }]
    }

    pub(super) fn apply_move(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((src, d)) = self.refactor.mv.take() else { return };
        let target = self.root.join(&q);
        let (Some(src_mod), Some(dst_mod)) = (self.module_name(&src), self.module_name(&target)) else { return };
        let Some(ed) = self.editors().find(|e| e.read(cx).path.as_deref() == Some(src.as_path())).cloned() else { return };
        let text = ed.read(cx).text_string();
        if text.get(d.name_range.clone()) != Some(d.name.as_str()) {
            self.status = tr("Move: the file changed; start again").into();
            return;
        }
        let Some((ty, _, _)) = self.ty_at_caret(&ed, cx) else { return self.no_ty(tr("Move")) };
        let fut = ty.references(&src, pos_of(&text, d.name_range.start));
        self.status = trf("Moving '{name}'…", &[("name", &d.name)]);
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let locs = match res {
                    Ok(l) => l,
                    Err(e) => {
                        this.status = format!("ty: {e}");
                        cx.notify();
                        return;
                    }
                };
                this.finish_move(&src, &text, &d, &target, &src_mod, &dst_mod, locs, cx);
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_move(
        &mut self,
        src: &Path,
        text: &str,
        d: &Definition,
        target: &Path,
        src_mod: &str,
        dst_mod: &str,
        locs: Vec<lsp::Location>,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = parse(text) else { return };
        let mut block = text[d.range.clone()].to_string();
        if !block.ends_with('\n') {
            block.push('\n');
        }
        // What the moved code needs: the source's imports of the names it uses, and the
        // source's own top-level names (imported back from it).
        let used = sig::names_in(&tree, text, d.range.clone());
        let mut need: Vec<String> = sig::imports(&tree, text).into_iter().filter(|i| i.names.iter().any(|(b, _)| used.contains(b))).map(|i| i.text).collect();
        let mut own: Vec<String> = sig::top_names(&tree, text).into_iter().filter(|n| *n != d.name && used.contains(n)).collect();
        own.dedup();
        if !own.is_empty() {
            need.push(format!("from {src_mod} import {}\n", own.join(", ")));
        }
        // The target: its own import of the name goes, the imports and the code come in.
        let existing = target.exists();
        let ttext = if existing { self.file_text(target, cx).unwrap_or_default() } else { String::new() };
        let ttree = parse(&ttext);
        need.retain(|l| !ttext.lines().any(|t| t.trim_end() == l.trim_end()));
        let mut tedits: Vec<(Range<usize>, String)> = Vec::new();
        let mut row = 0;
        if let Some(t) = &ttree {
            row = sig::import_row_byte(t, &ttext);
            if let Some(e) = sig::retarget_import(t, &ttext, src_mod, &d.name, None) {
                // The import being replaced may be the last one: the new imports go in its place.
                if e[0].0.end == row {
                    row = e[0].0.start;
                }
                tedits.extend(e);
            }
        }
        let imports: String = need.concat();
        let body = if ttext.trim().is_empty() {
            format!("{imports}{}{block}", if imports.is_empty() { "" } else { "\n\n" })
        } else {
            let sep = if ttext.ends_with("\n\n") {
                "\n"
            } else if ttext.ends_with('\n') {
                "\n\n"
            } else {
                "\n\n\n"
            };
            format!("{sep}{block}")
        };
        if !ttext.trim().is_empty() && !imports.is_empty() {
            let first = ttree.as_ref().is_none_or(|t| sig::imports(t, &ttext).is_empty());
            tedits.push((row..row, with_gap(imports, first, &ttext[row..])));
        }
        tedits.push((ttext.len()..ttext.len(), body));
        let new_target = apply_bytes(&ttext, tedits);
        // The source: the code goes; an import of the name from its new home if still used.
        let cut = sig::removal_range(text, d.range.clone());
        let mut sedits = vec![(cut.clone(), String::new())];
        let rest_uses = sig::names_in(&tree, text, 0..cut.start).contains(&d.name) || sig::names_in(&tree, text, cut.end..text.len()).contains(&d.name);
        if rest_uses {
            let at = sig::import_row_byte(&tree, text).min(cut.start);
            let first = sig::imports(&tree, text).is_empty();
            let after = if at == cut.start { &text[cut.end..] } else { &text[at..] };
            sedits.push((at..at, with_gap(format!("from {dst_mod} import {}\n", d.name), first, after)));
        }
        let mut files: Vec<lsp::FileEdits> = Vec::new();
        files.extend(diff_edit(text, &apply_bytes(text, sedits)).map(|e| (src.to_path_buf(), vec![e])));
        // Other modules: `from <source> import name` now imports from the target.
        let (mut updated, mut left) = (0, Vec::new());
        let mut others: Vec<PathBuf> = locs.into_iter().map(|l| l.path).filter(|p| !same_file(p, src) && !same_file(p, target)).collect();
        others.sort();
        others.dedup();
        for f in others {
            let Some(t) = self.file_text(&f, cx) else { continue };
            let edit = parse(&t).and_then(|tr| sig::retarget_import(&tr, &t, src_mod, &d.name, Some(dst_mod)));
            match edit.and_then(|e| diff_edit(&t, &apply_bytes(&t, e))) {
                Some(e) => {
                    updated += 1;
                    files.push((f, vec![e]));
                }
                None => left.push(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
            }
        }
        if existing {
            files.extend(diff_edit(&ttext, &new_target).map(|e| (target.to_path_buf(), vec![e])));
        } else {
            // New folders are reported to ty too (a namespace package is a folder).
            let mut created: Vec<PathBuf> = target.ancestors().skip(1).take_while(|d| !d.exists()).map(Path::to_path_buf).collect();
            created.reverse();
            let made = target.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(target, &new_target));
            if let Err(e) = made {
                self.status = trf("Move: cannot create {path}: {e}", &[("path", &target.display().to_string()), ("e", &e.to_string())]);
                return;
            }
            created.push(target.to_path_buf());
            self.ty_files_rescanned(&created, &[]);
        }
        let (_, failed) = self.apply_file_edits(files, cx);
        let mut s = trf("Moved '{name}' to {module}", &[("name", &d.name), ("module", dst_mod)]);
        if updated > 0 {
            s.push_str(&trf(", {imports} updated", &[("imports", &plural(updated, mark("{n} import"), mark("{n} imports")))]));
        }
        if !left.is_empty() {
            s.push_str(&trf("; check the usages in {files} (not a from-import)", &[("files", &left.join(", "))]));
        }
        if !failed.is_empty() {
            s.push_str(&trf("; could not write: {files}", &[("files", &failed.join("; "))]));
        }
        self.status = s;
    }

    // --- Introduce Parameter / Field ----------------------------------------------------

    pub(super) fn introduce(&mut self, field: bool, window: &mut Window, cx: &mut Context<Self>) {
        let title = if field { tr("Introduce Field") } else { tr("Introduce Parameter") };
        let Some(ed) = self.python_editor(window, cx) else {
            self.status = trf("{title} works in Python files", &[("title", title)]);
            return;
        };
        if let Some(r) = ed.read(cx).introduce_target() {
            return self.introduce_at(&ed, r, field, cx);
        }
        let choices = ed.update(cx, |e, _| e.expression_choices());
        match choices.len() {
            0 => self.status = trf("{title}: select an expression", &[("title", title)]),
            1 => self.introduce_at(&ed, choices[0].clone(), field, cx),
            _ => {
                let chars: Vec<char> = ed.read(cx).text_string().chars().collect();
                self.problems.intents = choices
                    .into_iter()
                    .map(|r| {
                        let s: String = chars[r.clone()].iter().collect();
                        let one = one_line(&s);
                        let label = if one.chars().count() > 60 { format!("{}…", one.chars().take(59).collect::<String>()) } else { one };
                        PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(Intent::PickIntroduce(r, field))) }
                    })
                    .collect();
                self.problems.intents_title = Some(tr("Expressions"));
                self.open_popup(PopupKind::Intentions);
            }
        }
    }

    /// Introduce the expression at chars `r`: a parameter with it as the default, or a field
    /// set in `__init__` (in the current method when it uses the method's locals).
    pub(super) fn introduce_at(&mut self, ed: &Entity<Editor>, r: Range<usize>, field: bool, cx: &mut Context<Self>) {
        let title = if field { tr("Introduce Field") } else { tr("Introduce Parameter") };
        let (text, tree, br) = {
            let e = ed.read(cx);
            let rope = e.buffer.rope();
            (e.text_string(), e.tree_copy(), rope.char_to_byte(r.start)..rope.char_to_byte(r.end))
        };
        let Some(tree) = tree.or_else(|| parse(&text)) else { return };
        let Some(d) = sig::definition_at(&tree, &text, br.start).filter(|d| !d.class && (!field || d.method)) else {
            self.status = if field { tr("Introduce Field works inside a method").into() } else { tr("Introduce Parameter works inside a function").into() };
            return;
        };
        let expr = text[br.clone()].to_string();
        let used = sig::names_in(&tree, &text, br.clone());
        let me = d.params.first().map(|p| p.name.clone()).unwrap_or_else(|| "self".into());
        let mut locals: Vec<String> = sig::local_names(&tree, &text, br.start).into_iter().filter(|n| used.contains(n) && (!field || *n != me)).collect();
        locals.sort();
        if !field && !locals.is_empty() {
            self.status = trf("{title}: the expression uses the local '{name}'", &[("title", title), ("name", &locals[0])]);
            return;
        }
        let taken = sig::names_in(&tree, &text, d.range.clone());
        let base = crate::editor::suggest_name(&expr);
        let mut name = base.clone();
        let mut k = 1;
        while taken.contains(&name) || (field && text.contains(&format!("{me}.{name}"))) {
            name = format!("{base}{k}");
            k += 1;
        }
        let line_start = text[..br.start].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = text[line_start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let mut edits = Vec::new();
        if field {
            edits.push((br.clone(), format!("{me}.{name}")));
            let set = format!("{me}.{name} = {expr}");
            match sig::init_set(&tree, &text, br.start, &set).filter(|_| locals.is_empty()) {
                Some(e) => edits.push(e),
                None => edits.push((line_start..line_start, format!("{indent}{set}\n"))),
            }
        } else {
            let Some(ins) = sig::add_param(&d, &format!("{name}={expr}")) else { return };
            edits.push(ins);
            edits.push((br.clone(), name.clone()));
        }
        // The caret on the new name, where the expression was.
        let shift: isize = edits.iter().filter(|(r2, _)| r2.start < br.start).map(|(r2, s)| s.len() as isize - r2.len() as isize).sum();
        ed.update(cx, |e, cx| e.apply_byte_edits(edits, cx));
        let at = (br.start as isize + shift).max(0) as usize + if field { me.len() + 1 } else { 0 };
        ed.update(cx, |e, _| {
            let rope = e.buffer.rope();
            let c = rope.byte_to_char(at.min(rope.len_bytes()));
            e.buffer.set_caret(c, false);
        });
        if field {
            self.status = trf("Introduced field '{name}'", &[("name", &format!("{me}.{name}"))]);
        } else {
            // Typing renames the parameter and its use together.
            self.local_rename(ed.clone(), cx);
            self.status = trf("Introduced parameter '{name}' (type to rename)", &[("name", &name)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_and_diffs() {
        let t = "ab\nçd\n";
        assert_eq!(pos_of(t, 6), Pos { line: 1, col: 2 });
        assert_eq!(byte_of(t, Pos { line: 1, col: 1 }), Some(5));
        assert_eq!(byte_of(t, Pos { line: 1, col: 9 }), Some(6));
        let e = diff_edit("def f(a, b):\n", "def f(b, a):\n").unwrap();
        assert_eq!((e.start, e.end, e.content.as_str()), (Pos { line: 0, col: 6 }, Pos { line: 0, col: 10 }, "b, a"));
        assert_eq!(apply_bytes("abcdef", vec![(4..5, "X".into()), (0..1, "".into()), (0..2, "zz".into())]), "bcdXf");
        assert_eq!(one_line("(\n    a,\n    b,\n"), "(a, b");
    }
}
