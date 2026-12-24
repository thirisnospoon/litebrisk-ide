//! Code › Generate (Alt+Insert), Override Methods (Ctrl+O) and Implement Methods (Ctrl+I) in
//! a Python class. Base classes are found by ty's go to definition when ty runs (library
//! classes too), else in the same file, its `from ... import`s and the project's symbol
//! index; their bases follow.

use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use gpui::{Context, Window};
use i18n::{tr, trf};
use lint::Pos;
use std::path::{Path, PathBuf};
use syntax::{ClassInfo, Lang, Method, OutlineKind, SyntaxTree};

fn item(label: String, detail: String, intent: Intent) -> PopupItem {
    PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(intent)) }
}

/// The class `name` (or the one at `row`) in `text`.
fn class_in(text: &str, name: &str, row: Option<usize>) -> Option<ClassInfo> {
    let mut t = SyntaxTree::new(Lang::Python);
    t.parse(text);
    syntax::class_named(t.tree()?, text, name, row)
}

/// The folder a file's absolute imports start from: above its outermost package.
fn package_root(file: &Path) -> Option<&Path> {
    file.ancestors().skip(1).find(|d| !d.join("__init__.py").is_file())
}

/// What stands before the dot of a dotted name whose last part begins at `byte`: `a.b` of
/// `a.b.Base`, else nothing.
fn qualifier(text: &str, byte: usize) -> &str {
    let before = text.get(..byte).and_then(|t| t.strip_suffix('.')).unwrap_or("");
    &before[before.rfind(|c: char| !c.is_alphanumeric() && c != '_' && c != '.').map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8))..]
}

/// Where the imports of `text` say that `name`, or `qualifier.name`, is: candidate files and
/// the name in that module (relative imports from `file`'s folder, absolute from `root` and
/// from the packages `file` is among).
fn imported(text: &str, qualifier: &str, name: &str, file: &Path, root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut add = |module: &str, name: &str| {
        let dots = module.len() - module.trim_start_matches('.').len();
        let rel = module.trim_start_matches('.').replace('.', "/");
        let bases = if dots > 0 { [file.ancestors().nth(dots), None] } else { [Some(root), package_root(file).filter(|r| *r != root)] };
        for base in bases.into_iter().flatten() {
            out.push((base.join(format!("{rel}.py")), name.to_string()));
            out.push((base.join(&rel).join("__init__.py"), name.to_string()));
        }
    };
    let (head, rest) = qualifier.split_once('.').unwrap_or((qualifier, ""));
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let mut l = line.split('#').next().unwrap_or_default().trim().to_string();
        if l.starts_with("from ") && l.contains('(') {
            while !l.contains(')') {
                let Some(more) = lines.next() else { break };
                l.push(' ');
                l.push_str(more.split('#').next().unwrap_or_default().trim());
            }
        }
        let renamed = |n: &str| n.trim().split_once(" as ").map_or((n.trim().to_string(), n.trim().to_string()), |(a, b)| (a.trim().to_string(), b.trim().to_string()));
        if let Some((module, names)) = l.strip_prefix("from ").and_then(|r| r.split_once(" import ")) {
            for (orig, alias) in names.trim().trim_matches(['(', ')']).split(',').map(renamed) {
                if qualifier.is_empty() && alias == name {
                    add(module.trim(), &orig);
                } else if !qualifier.is_empty() && alias == head {
                    let within = if module.trim().ends_with('.') { module.trim().to_string() } else { format!("{}.", module.trim()) };
                    add(format!("{within}{orig}.{rest}").trim_end_matches('.'), name);
                }
            }
        } else if let Some(modules) = l.strip_prefix("import ").filter(|_| !qualifier.is_empty()) {
            for (module, alias) in modules.split(',').map(renamed) {
                if alias == qualifier {
                    add(&module, name);
                }
            }
        }
    }
    out
}

/// A base class still to look up: its name with what stands before the dot, ty's (file, row)
/// for it, and the file naming it.
type PendingBase = (String, String, Option<(PathBuf, usize)>, PathBuf);

/// Methods of `c`'s bases, nearest first (a name once), with the class each comes from.
/// `located`: ty's (file, row) for each direct base, when ty answered.
pub(super) fn base_methods(
    c: &ClassInfo,
    file: &Path,
    root: &Path,
    text: &str,
    located: Vec<Option<(PathBuf, usize)>>,
    index: &[(String, PathBuf)],
) -> Vec<(Method, String)> {
    let load = |p: &Path| if p == file { Some(text.to_string()) } else { std::fs::read_to_string(p).ok() };
    let mut queue: std::collections::VecDeque<PendingBase> =
        c.bases.iter().zip(located.into_iter().chain(std::iter::repeat(None))).map(|((b, byte), loc)| (b.clone(), qualifier(text, *byte).to_string(), loc, file.to_path_buf())).collect();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<(Method, String)> = Vec::new();
    while let Some((name, of, loc, from)) = queue.pop_front() {
        if name == "object" || !seen.insert(name.clone()) || seen.len() > 30 {
            continue;
        }
        let found = loc
            .and_then(|(p, row)| Some((class_in(&load(&p)?, &name, Some(row))?, p)))
            .or_else(|| Some((class_in(&load(&from).filter(|_| of.is_empty())?, &name, None)?, from.clone())))
            .or_else(|| imported(&load(&from)?, &of, &name, &from, root).into_iter().find_map(|(p, orig)| Some((class_in(&load(&p)?, &orig, None)?, p))))
            .or_else(|| index.iter().filter(|(n, _)| *n == name).find_map(|(_, p)| Some((class_in(&load(p)?, &name, None)?, p.clone()))));
        let Some((base, at)) = found else { continue };
        for m in base.methods {
            if !out.iter().any(|(o, _)| o.name == m.name) {
                out.push((m, base.name.clone()));
            }
        }
        let its = load(&at).unwrap_or_default();
        queue.extend(base.bases.into_iter().map(|(b, byte)| (b, qualifier(&its, byte).to_string(), None, at.clone())));
    }
    out
}

/// Where the bases of `c` are named in `text`.
pub(super) fn base_places(c: &ClassInfo, text: &str) -> Vec<Pos> {
    c.bases.iter().map(|(_, b)| super::refactor_ui::pos_of(text, *b)).collect()
}

impl Workspace {
    /// The project's classes by name, with their files.
    pub(super) fn class_index(&self) -> Vec<(String, PathBuf)> {
        match (&self.symbols.list, &self.symbols.files) {
            (Some(list), Some(files)) => list.iter().filter(|s| s.kind == OutlineKind::Class).map(|s| (s.name.to_string(), files.abs(s.file))).collect(),
            _ => Vec::new(),
        }
    }

    /// Alt+Insert in a Python class.
    pub(super) fn generate_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let Some(c) = ed.update(cx, |e, _| e.class_at_caret()) else {
            self.status = tr("Generate: put the caret inside a Python class").into();
            cx.notify();
            return;
        };
        let has = |n: &str| c.methods.iter().any(|m| m.name == n);
        let mut items = vec![
            item(tr("Override Methods…").into(), "Ctrl+O".into(), Intent::Overrides(false)),
            item(tr("Implement Methods…").into(), "Ctrl+I".into(), Intent::Overrides(true)),
        ];
        if !has("__init__") {
            items.push(item("__init__".into(), tr("from class fields").into(), Intent::Member(syntax::gen_init(&c))));
        }
        let fields = syntax::data_fields(&c);
        if !has("__repr__") {
            items.push(item("__repr__".into(), String::new(), Intent::Member(syntax::gen_repr(&c))));
        }
        if !has("__eq__") && !fields.is_empty() {
            items.push(item("__eq__".into(), String::new(), Intent::Member(syntax::gen_eq(&c))));
        }
        for f in syntax::property_candidates(&c) {
            items.push(item(trf("Property '{name}'", &[("name", f.trim_start_matches('_'))]), format!("self.{f}"), Intent::Member(syntax::gen_property(&f))));
        }
        if super::entity_ui::may_be_model(&c) {
            items.push(item(tr(keymap::Action::CreateEntity.info().title).into(), tr("for the API, with a preview").into(), Intent::CreateEntity));
        }
        self.problems.intents = items;
        self.problems.intents_title = Some(tr("Generate"));
        self.open_popup(PopupKind::Intentions);
        cx.notify();
    }

    /// Ctrl+O / Ctrl+I: the bases' methods (and `object`'s) to override, or the abstract
    /// ones to implement.
    pub(super) fn override_methods(&mut self, implement: bool, window: &mut Window, cx: &mut Context<Self>) {
        let what = if implement { tr("Implement Methods") } else { tr("Override Methods") };
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let (c, path, text) = ed.update(cx, |e, _| (e.class_at_caret(), e.path.clone(), e.text_string()));
        let (Some(c), Some(path)) = (c, path) else {
            self.status = trf("{action}: put the caret inside a Python class", &[("action", what)]);
            self.problems.intents.clear();
            cx.notify();
            return;
        };
        let ty = self.ty_at_caret(&ed, cx).map(|(ty, p, _)| (ty, p));
        let asks: Vec<_> = base_places(&c, &text).into_iter().map(|at| ty.as_ref().map(|(t, p)| t.definition(p, at))).collect();
        self.ensure_symbols(cx);
        let index = self.class_index();
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let mut located = Vec::new();
            for ask in asks {
                let loc = match ask {
                    Some(f) => f.await.ok().and_then(|l| l.into_iter().next()).map(|l| (l.path, l.start.line)),
                    None => None,
                };
                located.push(loc);
            }
            let own: Vec<String> = c.methods.iter().map(|m| m.name.clone()).collect();
            let mut found = bg.spawn(async move { base_methods(&c, &path, &root, &text, located, &index) }).await;
            found.retain(|(m, _)| !own.contains(&m.name) && !(m.name.starts_with("__") && !m.name.ends_with("__")));
            if implement {
                found.retain(|(m, _)| m.decorators.iter().any(|d| d.contains("abstractmethod")));
            } else {
                for m in syntax::object_methods() {
                    if !own.contains(&m.name) && !found.iter().any(|(o, _)| o.name == m.name) {
                        found.push((m, "object".into()));
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                if found.is_empty() {
                    this.problems.intents.clear();
                    this.status = if implement { tr("Implement Methods: nothing to implement") } else { tr("Override Methods: nothing to override") }.into();
                } else {
                    this.problems.intents = found
                        .iter()
                        .map(|(m, base)| item(format!("{}({})", m.name, m.params), base.clone(), Intent::Member(syntax::gen_override(m, base))))
                        .collect();
                    this.problems.intents_title = Some(if implement { tr("Select Methods to Implement") } else { tr("Select Methods to Override") });
                    this.open_popup(PopupKind::Intentions);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bases_of_a_library_class() {
        let root = std::env::temp_dir().join(format!("litebrisk-bases-{}", std::process::id()));
        for (rel, text) in [
            ("lib/pkg/__init__.py", ""),
            ("lib/pkg/views.py", "from pkg import mixins, other as o\nfrom .sub import (\n    Third,  # why\n    Fourth as F,\n)\nimport pkg.sub.deep\n\n\nclass View(mixins.One, o.Two, F, pkg.sub.deep.Five):\n    def own(self): ...\n"),
            ("lib/pkg/mixins.py", "class One:\n    def one(self): ...\n"),
            ("lib/pkg/other.py", "from . import mixins\nclass Two(mixins.One):\n    def two(self): ...\n"),
            ("lib/pkg/sub/__init__.py", "class Fourth:\n    def four(self): ...\n"),
            ("lib/pkg/sub/deep.py", "class Five:\n    def five(self): ...\n"),
            ("project/app.py", "from pkg import views\nclass Mine(views.View):\n    x = 1\n"),
        ] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let (file, project) = (root.join("project/app.py"), root.join("project"));
        let text = std::fs::read_to_string(&file).unwrap();
        let c = class_in(&text, "Mine", None).unwrap();
        let of_ty = vec![Some((root.join("lib/pkg/views.py"), 8))];
        let names: Vec<String> = base_methods(&c, &file, &project, &text, of_ty, &[]).into_iter().map(|(m, of)| format!("{of}.{}", m.name)).collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(names, ["View.own", "One.one", "Two.two", "Fourth.four", "Five.five"]);
    }

    #[test]
    fn before_the_last_dot() {
        assert_eq!((qualifier("(a.b.C", 5), qualifier("(C", 1), qualifier("є a.C", 5), qualifier("C", 0), qualifier("C", 9)), ("a.b", "", "a", "", ""));
    }
}
