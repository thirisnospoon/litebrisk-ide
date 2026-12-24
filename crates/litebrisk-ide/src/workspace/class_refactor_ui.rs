//! Class refactorings: Pull Members Up, Push Members Down, Extract Superclass and Copy Class
//! (F5 on a class). The popup takes the member names (`a, b`), the class's base classes are
//! found through the module's imports, and its subclasses through ty's usages of its name.
//! `syntax::classes` computes the edits; each file changes as one undo step.

use super::problems_ui::Intent;
use super::refactor_ui::{apply_bytes, diff_edit, parse, pos_of, same_file, with_gap};
use super::{PopupItem, PopupKind, Target, Workspace};
use gpui::{Context, Window};
use std::ops::Range;
use std::path::{Path, PathBuf};
use syntax::classes::{self as cls, Class, Edit};
use syntax::signature as sig;

/// The class a class refactoring started on, and what was found around it.
#[derive(Clone, Debug)]
pub(super) struct ClassJob {
    pub path: PathBuf,
    pub name: String,
    /// The class name's byte offset when the popup opened: the same class must be there.
    pub at: usize,
    /// Pull Members Up: the base classes found in the project (file, class name).
    pub bases: Vec<(PathBuf, String)>,
    /// Push Members Down: the subclasses (file, class name).
    pub subs: Vec<(PathBuf, String)>,
    /// The texts of the files involved when the popup opened, for its items.
    pub texts: Vec<(PathBuf, String)>,
}

impl ClassJob {
    fn text_of(&self, p: &Path) -> Option<&String> {
        self.texts.iter().find(|(q, _)| same_file(q, p)).map(|(_, t)| t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClassOp {
    PullUp,
    PushDown,
    ExtractSuperclass,
    Copy,
}

impl ClassOp {
    fn title(self) -> &'static str {
        match self {
            ClassOp::PullUp => i18n::tr("Pull Members Up"),
            ClassOp::PushDown => i18n::tr("Push Members Down"),
            ClassOp::ExtractSuperclass => i18n::tr("Extract Superclass"),
            ClassOp::Copy => i18n::tr("Copy Class"),
        }
    }
}

fn note(label: String) -> PopupItem {
    PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Note }
}

fn names_text(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("'{one}'"),
        _ => names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", "),
    }
}

impl Workspace {
    /// The class at the caret of the Python editor: file, text, tree and class, and the
    /// member the caret is on.
    fn class_here(&self, window: &Window, cx: &gpui::App) -> Option<(PathBuf, String, syntax::Tree, Class, Option<String>)> {
        let ed = self.python_editor(window, cx)?;
        let e = ed.read(cx);
        let path = e.path.clone()?;
        let text = e.text_string();
        let tree = e.tree_copy().or_else(|| parse(&text))?;
        let byte = e.buffer.rope().char_to_byte(e.buffer.primary().head);
        let c = cls::class_at(&tree, &text, byte)?;
        let member = c.member_at(byte).map(|m| m.name.clone());
        Some((path, text, tree, c, member))
    }

    /// True when the caret of the focused Python editor is in a class (F5 copies the class).
    pub(super) fn caret_in_class(&self, window: &Window, cx: &gpui::App) -> bool {
        self.class_here(window, cx).is_some()
    }

    /// A module's file: `pkg.mod` under the project (or its `src`), `.mod` beside `from`.
    fn module_file(&self, module: &str, from: &Path) -> Option<PathBuf> {
        let dots = module.chars().take_while(|c| *c == '.').count();
        let rest = &module[dots..];
        if rest.is_empty() {
            return None;
        }
        let mut roots = Vec::new();
        if dots > 0 {
            let mut d = from.parent()?.to_path_buf();
            for _ in 1..dots {
                d = d.parent()?.to_path_buf();
            }
            roots.push(d);
        } else {
            roots.push(self.root.clone());
            roots.push(self.root.join("src"));
        }
        let rel = rest.replace('.', "/");
        roots.into_iter().flat_map(|r| [r.join(format!("{rel}.py")), r.join(&rel).join("__init__.py")]).find(|p| p.is_file())
    }

    /// Where a base class written as `base` in `path` is defined in the project.
    fn find_base(&self, path: &Path, text: &str, tree: &syntax::Tree, base: &str) -> Option<(PathBuf, String)> {
        let plain = base.split('[').next().unwrap_or(base).trim();
        let name = cls::base_name(plain).to_string();
        if !plain.contains('.') {
            if cls::top_class(tree, text, &name).is_some() {
                return Some((path.to_path_buf(), name));
            }
            let imp = sig::imports(tree, text).into_iter().find(|i| i.from.is_some() && i.names.iter().any(|(b, _)| *b == name))?;
            let what = imp.names.iter().find(|(b, _)| *b == name).map(|(_, w)| w.clone())?;
            return Some((self.module_file(imp.from.as_deref()?, path)?, what));
        }
        let module = plain.rsplit_once('.').map(|(m, _)| m)?;
        Some((self.module_file(module, path)?, name))
    }

    pub(super) fn class_refactor(&mut self, op: ClassOp, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, text, tree, c, member)) = self.class_here(window, cx) else {
            self.status = i18n::trf("{action}: put the caret in a class", &[("action", op.title())]);
            return;
        };
        let mut job = ClassJob {
            path: path.clone(),
            name: c.name.clone(),
            at: c.name_range.start,
            bases: Vec::new(),
            subs: Vec::new(),
            texts: vec![(path.clone(), text.clone())],
        };
        let members = || member.clone().unwrap_or_else(|| c.member_names().join(", "));
        match op {
            ClassOp::PullUp => {
                for b in &c.bases {
                    if let Some(found) = self.find_base(&path, &text, &tree, b) {
                        let Some(t) = self.file_text(&found.0, cx) else { continue };
                        let ok = parse(&t).is_some_and(|tr| cls::top_class(&tr, &t, &found.1).is_some());
                        if ok && !job.bases.contains(&found) {
                            if job.text_of(&found.0).is_none() {
                                job.texts.push((found.0.clone(), t));
                            }
                            job.bases.push(found);
                        }
                    }
                }
                if job.bases.is_empty() {
                    self.status = i18n::trf("Pull Members Up: no base class of '{name}' is in the project", &[("name", &c.name)]);
                    return;
                }
                self.open_class_popup(PopupKind::PullUp, job, members());
            }
            ClassOp::PushDown => self.find_subclasses(job, members(), &text, &tree, window, cx),
            ClassOp::ExtractSuperclass => {
                let q = format!("{}Base: {}", c.name, member.clone().unwrap_or_default());
                self.open_class_popup(PopupKind::ExtractSuperclass, job, q);
            }
            ClassOp::Copy => {
                let q = format!("{}Copy", c.name);
                self.open_class_popup(PopupKind::CopyClass, job, q);
            }
        }
    }

    fn open_class_popup(&mut self, kind: PopupKind, job: ClassJob, query: String) {
        self.refactor.class = Some(job);
        self.open_popup(kind);
        if let Some(pp) = self.popup.as_mut() {
            pp.query = query;
        }
        self.refresh_popup();
    }

    /// Push Members Down: the subclasses in this file, and through ty's usages of the class
    /// name, those in other files; then the popup.
    fn find_subclasses(&mut self, mut job: ClassJob, query: String, text: &str, tree: &syntax::Tree, window: &mut Window, cx: &mut Context<Self>) {
        for c in cls::classes(tree, text) {
            if c.bases.iter().any(|b| cls::base_name(b) == job.name) {
                job.subs.push((job.path.clone(), c.name));
            }
        }
        let Some(ed) = self.python_editor(window, cx) else { return };
        let ty = self.ty_at_caret(&ed, cx).map(|(t, _, _)| t);
        let Some(ty) = ty else {
            if job.subs.is_empty() {
                self.status = i18n::trf("Push Members Down: no subclasses of '{name}' in this file, and ty is not running to look further", &[("name", &job.name)]);
                return;
            }
            self.status = i18n::tr("Push Members Down: only this file was searched (ty is not running)").into();
            return self.open_class_popup(PopupKind::PushDown, job, query);
        };
        let fut = ty.references(&job.path, pos_of(text, job.at));
        self.status = i18n::trf("Looking for subclasses of '{name}'…", &[("name", &job.name)]);
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = this.update_in(cx, |this, _, cx| {
                for l in res.unwrap_or_default() {
                    if same_file(&l.path, &job.path) {
                        continue;
                    }
                    let Some(t) = this.file_text(&l.path, cx) else { continue };
                    let Some(tr) = parse(&t) else { continue };
                    let Some(b) = super::refactor_ui::byte_of(&t, l.start) else { continue };
                    // A usage among a class's bases makes that class a subclass.
                    for c in cls::classes(&tr, &t) {
                        let inside = c.args_range.as_ref().is_some_and(|r| r.contains(&b));
                        let entry = (l.path.clone(), c.name.clone());
                        if inside && !job.subs.contains(&entry) {
                            job.subs.push(entry);
                            if job.text_of(&l.path).is_none() {
                                job.texts.push((l.path.clone(), t.clone()));
                            }
                        }
                    }
                }
                if job.subs.is_empty() {
                    this.status = i18n::trf("Push Members Down: no subclasses of '{name}' found", &[("name", &job.name)]);
                } else {
                    this.status.clear();
                    this.open_class_popup(PopupKind::PushDown, job, query);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The class of the job in `text`, if it is still where it was.
    fn job_class(job: &ClassJob, text: &str) -> Option<(syntax::Tree, Class)> {
        let tree = parse(text)?;
        let c = cls::classes(&tree, text).into_iter().find(|c| c.name == job.name && c.name_range.start == job.at)?;
        Some((tree, c))
    }

    fn rel_to(&self, p: &Path, own: &Path) -> String {
        if same_file(p, own) {
            return i18n::tr("this file").into();
        }
        p.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.to_string_lossy().to_string())
    }

    pub(super) fn class_items(&self, kind: PopupKind, q: &str) -> Vec<PopupItem> {
        let Some(job) = self.refactor.class.clone() else { return Vec::new() };
        let Some(text) = job.text_of(&job.path).cloned() else { return Vec::new() };
        let Some((tree, c)) = Self::job_class(&job, &text) else { return vec![note(i18n::tr("The file changed; start again").into())] };
        match kind {
            PopupKind::PullUp => {
                let names = cls::parse_members(q);
                job.bases
                    .iter()
                    .enumerate()
                    .map(|(i, (file, base))| {
                        let same = same_file(file, &job.path);
                        let bt = job.text_of(file).cloned();
                        let plan =
                            bt.as_ref().and_then(|t| parse(t).map(|tr| (t, tr))).and_then(|(t, tr)| cls::top_class(&tr, t, base).map(|b| (t.clone(), b)));
                        match plan.map(|(t, b)| cls::pull_up(&text, &c, &names, &t, &b, same)) {
                            Some(Ok(p)) => PopupItem {
                                label: i18n::trf("Pull {members} up to {base}", &[("members", &names_text(&names)), ("base", base)]),
                                detail: match p.warnings.first() {
                                    Some(w) => format!("{}; {w}", self.rel_to(file, &job.path)),
                                    None => self.rel_to(file, &job.path),
                                },
                                hint: "Enter".into(),
                                target: Target::Intention(Box::new(Intent::ClassRefactor(ClassOp::PullUp, q.to_string(), i))),
                            },
                            Some(Err(e)) => note(i18n::trf("Cannot pull up to {base}: {error}", &[("base", base), ("error", &e.to_string())])),
                            None => note(i18n::trf("{base} is no longer in {file}", &[("base", base), ("file", &self.rel_to(file, &job.path))])),
                        }
                    })
                    .collect()
            }
            PopupKind::PushDown => {
                let names = cls::parse_members(q);
                let subs: Vec<String> = job.subs.iter().map(|(_, s)| s.clone()).collect();
                match cls::push_down(&text, &c, &names, &[]).map(|_| ()).or_else(|e| if e.starts_with("No subclasses") { Ok(()) } else { Err(e) }) {
                    Err(e) => vec![note(i18n::trf("Cannot push down: {error}", &[("error", &e.to_string())]))],
                    Ok(()) => vec![PopupItem {
                        label: i18n::trf("Push {members} down to {classes}", &[("members", &names_text(&names)), ("classes", &subs.join(", "))]),
                        detail: if subs.len() == 1 {
                            i18n::trf("1 subclass of '{name}'", &[("name", &c.name)])
                        } else {
                            i18n::trf("{n} subclasses of '{name}'", &[("n", &subs.len().to_string()), ("name", &c.name)])
                        },
                        hint: "Enter".into(),
                        target: Target::Intention(Box::new(Intent::ClassRefactor(ClassOp::PushDown, q.to_string(), 0))),
                    }],
                }
            }
            PopupKind::ExtractSuperclass => {
                let (name, names) = cls::parse_extract(q);
                let taken = sig::top_names(&tree, &text);
                match cls::extract_superclass(&text, &c, &name, &names, &taken) {
                    Ok(_) => {
                        let what = if names.is_empty() { i18n::tr("no members").to_string() } else { names_text(&names) };
                        vec![PopupItem {
                            label: i18n::trf("class {name} with {members}", &[("name", &name), ("members", &what)]),
                            detail: i18n::trf("{class} then derives from {name}", &[("class", &c.name), ("name", &name)]),
                            hint: "Enter".into(),
                            target: Target::Intention(Box::new(Intent::ClassRefactor(ClassOp::ExtractSuperclass, q.to_string(), 0))),
                        }]
                    }
                    Err(e) => vec![note(i18n::trf("Cannot extract: {error}", &[("error", &e.to_string())]))],
                }
            }
            PopupKind::CopyClass => {
                let name = q.trim();
                let taken = sig::top_names(&tree, &text);
                match cls::copy_class(&tree, &text, &c, name, &taken) {
                    Ok(_) => vec![PopupItem {
                        label: i18n::trf("Copy '{class}' as '{name}'", &[("class", &c.name), ("name", name)]),
                        detail: i18n::tr("right after it, in this file").into(),
                        hint: "Enter".into(),
                        target: Target::Intention(Box::new(Intent::ClassRefactor(ClassOp::Copy, name.to_string(), 0))),
                    }],
                    Err(e) => vec![note(i18n::trf("Cannot copy: {error}", &[("error", &e.to_string())]))],
                }
            }
            _ => Vec::new(),
        }
    }

    /// The import lines `ranges` of `text` need in a file with `ttext`: the module's imports
    /// of the names they use and, with `own_module`, its own top-level names they use.
    fn imports_for(tree: &syntax::Tree, text: &str, ranges: &[Range<usize>], own_module: Option<&str>, skip: &[String], ttext: &str) -> (String, Vec<String>) {
        let mut used = std::collections::HashSet::new();
        for r in ranges {
            used.extend(sig::names_in(tree, text, r.clone()));
        }
        let ttree = parse(ttext);
        let defined: Vec<String> = ttree.as_ref().map(|t| sig::top_names(t, ttext)).unwrap_or_default();
        let mut lines: Vec<String> =
            sig::imports(tree, text).into_iter().filter(|i| i.names.iter().any(|(b, _)| used.contains(b) && !defined.contains(b))).map(|i| i.text).collect();
        let own: Vec<String> = sig::top_names(tree, text).into_iter().filter(|n| used.contains(n) && !skip.contains(n) && !defined.contains(n)).collect();
        let mut missing = Vec::new();
        match own_module {
            Some(m) if !own.is_empty() => lines.push(format!("from {m} import {}\n", own.join(", "))),
            _ => missing = own,
        }
        lines.retain(|l| !ttext.lines().any(|t| t.trim_end() == l.trim_end()));
        lines.dedup();
        (lines.concat(), missing)
    }

    /// The edit adding `imports` to a module.
    fn import_edit(ttext: &str, imports: &str) -> Option<(Range<usize>, String)> {
        if imports.is_empty() {
            return None;
        }
        let tree = parse(ttext)?;
        let row = sig::import_row_byte(&tree, ttext);
        let first = sig::imports(&tree, ttext).is_empty();
        Some((row..row, with_gap(imports.to_string(), first, &ttext[row..])))
    }

    pub(super) fn apply_class_refactor(&mut self, op: ClassOp, q: String, which: usize, cx: &mut Context<Self>) {
        let Some(job) = self.refactor.class.take() else { return };
        let Some(text) = self.file_text(&job.path, cx) else { return };
        let Some((tree, c)) = Self::job_class(&job, &text) else {
            self.status = i18n::trf("{action}: the file changed; start again", &[("action", op.title())]);
            return;
        };
        let mut files: Vec<lsp::FileEdits> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let status = match op {
            ClassOp::PullUp => {
                let names = cls::parse_members(&q);
                let Some((file, base)) = job.bases.get(which).cloned() else { return };
                let same = same_file(&file, &job.path);
                let Some(bt) = (if same { Some(text.clone()) } else { self.file_text(&file, cx) }) else { return };
                let Some(b) = parse(&bt).and_then(|tr| cls::top_class(&tr, &bt, &base)) else { return };
                let plan = match cls::pull_up(&text, &c, &names, &bt, &b, same) {
                    Ok(p) => p,
                    Err(e) => {
                        self.status = i18n::trf("Pull Members Up: {error}", &[("error", &e.to_string())]);
                        return;
                    }
                };
                warnings.extend(plan.warnings.clone());
                files.extend(diff_edit(&text, &apply_bytes(&text, plan.edits)).map(|e| (job.path.clone(), vec![e])));
                if !same {
                    // The base's module gets the imports the members need; names of the
                    // subclass's module are not imported back (that would be circular).
                    let ranges: Vec<Range<usize>> = names.iter().filter_map(|n| c.member(n).map(|m| m.range.clone())).collect();
                    let (imports, missing) = Self::imports_for(&tree, &text, &ranges, None, std::slice::from_ref(&c.name), &bt);
                    if !missing.is_empty() {
                        warnings.push(i18n::trf(
                            "{names} not imported into {file}",
                            &[("names", &missing.iter().map(|m| format!("'{m}'")).collect::<Vec<_>>().join(", ")), ("file", &self.rel_to(&file, &job.path))],
                        ));
                    }
                    let mut other = plan.other;
                    other.extend(Self::import_edit(&bt, &imports));
                    files.extend(diff_edit(&bt, &apply_bytes(&bt, other)).map(|e| (file.clone(), vec![e])));
                }
                i18n::trf("Pulled {members} up to {base}", &[("members", &names_text(&names)), ("base", &base)])
            }
            ClassOp::PushDown => {
                let names = cls::parse_members(&q);
                // Each subclass with its file's text; those in the class's own file share it.
                let mut loaded: Vec<(PathBuf, String, Class)> = Vec::new();
                for (file, sub) in &job.subs {
                    let t = if same_file(file, &job.path) { Some(text.clone()) } else { self.file_text(file, cx) };
                    let Some(t) = t else { continue };
                    if let Some(s) = parse(&t).and_then(|tr| cls::classes(&tr, &t).into_iter().find(|k| k.name == *sub)) {
                        loaded.push((file.clone(), t, s));
                    }
                }
                let pairs: Vec<(&str, &Class)> = loaded.iter().map(|(_, t, s)| (t.as_str(), s)).collect();
                let (plan, per) = match cls::push_down(&text, &c, &names, &pairs) {
                    Ok(x) => x,
                    Err(e) => {
                        self.status = i18n::trf("Push Members Down: {error}", &[("error", &e.to_string())]);
                        return;
                    }
                };
                warnings.extend(plan.warnings.clone());
                let mut own = plan.edits;
                let mut others: Vec<(PathBuf, String, Vec<Edit>)> = Vec::new();
                let base_mod = lsp::module_name(&self.root, &job.path);
                let ranges: Vec<Range<usize>> = names.iter().filter_map(|n| c.member(n).map(|m| m.range.clone())).collect();
                for ((file, t, _), edits) in loaded.iter().zip(per) {
                    if edits.is_empty() {
                        continue;
                    }
                    if same_file(file, &job.path) {
                        own.extend(edits);
                    } else if let Some(o) = others.iter_mut().find(|o| same_file(&o.0, file)) {
                        o.2.extend(edits);
                    } else {
                        others.push((file.clone(), t.clone(), edits));
                    }
                }
                for (file, t, mut edits) in others {
                    let (imports, _) = Self::imports_for(&tree, &text, &ranges, base_mod.as_deref(), &names, &t);
                    edits.extend(Self::import_edit(&t, &imports));
                    files.extend(diff_edit(&t, &apply_bytes(&t, edits)).map(|e| (file, vec![e])));
                }
                files.insert(0, (job.path.clone(), diff_edit(&text, &apply_bytes(&text, own)).into_iter().collect()));
                let subs: Vec<String> = loaded.iter().map(|(_, _, s)| s.name.clone()).collect();
                i18n::trf("Pushed {members} down to {classes}", &[("members", &names_text(&names)), ("classes", &subs.join(", "))])
            }
            ClassOp::ExtractSuperclass => {
                let (name, names) = cls::parse_extract(&q);
                let taken = sig::top_names(&tree, &text);
                match cls::extract_superclass(&text, &c, &name, &names, &taken) {
                    Ok(e) => files.extend(diff_edit(&text, &apply_bytes(&text, e)).map(|e| (job.path.clone(), vec![e]))),
                    Err(e) => {
                        self.status = i18n::trf("Extract Superclass: {error}", &[("error", &e.to_string())]);
                        return;
                    }
                }
                i18n::trf("Extracted superclass '{name}' from '{class}'", &[("name", &name), ("class", &c.name)])
            }
            ClassOp::Copy => {
                let name = q.trim().to_string();
                let taken = sig::top_names(&tree, &text);
                match cls::copy_class(&tree, &text, &c, &name, &taken) {
                    Ok(e) => files.extend(diff_edit(&text, &apply_bytes(&text, vec![e])).map(|e| (job.path.clone(), vec![e]))),
                    Err(e) => {
                        self.status = i18n::trf("Copy Class: {error}", &[("error", &e.to_string())]);
                        return;
                    }
                }
                i18n::trf("Copied '{class}' as '{name}'", &[("class", &c.name), ("name", &name)])
            }
        };
        files.retain(|(_, e)| !e.is_empty());
        let n = files.len();
        let (_, failed) = self.apply_file_edits(files, cx);
        let mut s = status;
        if n > 1 {
            s.push(' ');
            s.push_str(&i18n::trf("({n} files changed)", &[("n", &n.to_string())]));
        }
        if !warnings.is_empty() {
            s.push_str("; ");
            s.push_str(&i18n::trf("check: {warnings}", &[("warnings", &warnings.join("; "))]));
        }
        if !failed.is_empty() {
            s.push_str("; ");
            s.push_str(&i18n::trf("could not write: {files}", &[("files", &failed.join("; "))]));
        }
        self.status = s;
    }
}
