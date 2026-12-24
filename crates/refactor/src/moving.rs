//! Moving code between modules, and modules between folders: every import that names what
//! moved, relative ones too, `module.name`, and the imports the moved code needs itself.

use crate::project::{binding, split_dots, Binding, Module, Project, Thing};
use crate::rename::{changes, Change, Edits};
use crate::signature::Left;
use crate::uses::{object_of, occurrences, Finder, Why};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use syntax::signature as sig;
use syntax::{Node, ScopeKind};

/// One import statement anywhere in a file.
struct Import {
    range: Range<usize>,
    /// `from` this: its place, dots and name.
    from: Option<(Range<usize>, usize, String)>,
    names: Vec<Imported>,
}

struct Imported {
    /// With its `as`.
    range: Range<usize>,
    /// What is imported, dotted for `import a.b`.
    what: String,
    what_range: Range<usize>,
    alias: Option<String>,
}

fn imports(m: &Module) -> Vec<Import> {
    let mut out = Vec::new();
    let mut stack = vec![m.tree.root_node()];
    while let Some(n) = stack.pop() {
        if matches!(n.kind(), "import_statement" | "import_from_statement") {
            let joined = |n: Node| m.src(n).split_whitespace().collect::<String>();
            let from = n.child_by_field_name("module_name").map(|x| {
                let (dots, module) = split_dots(&joined(x));
                (x.byte_range(), dots, module)
            });
            let mut c = n.walk();
            let names = n.children_by_field_name("name", &mut c).map(|x| {
                let what = x.child_by_field_name("name").unwrap_or(x);
                Imported { range: x.byte_range(), what: joined(what), what_range: what.byte_range(), alias: x.child_by_field_name("alias").map(|a| m.src(a).to_string()) }
            });
            let names = names.collect();
            out.push(Import { range: n.byte_range(), from, names });
            continue;
        }
        if crate::classes::is_block(n.kind()) {
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
    }
    out.sort_by_key(|i| i.range.start);
    out
}

/// The folder a file imports relative to.
fn folder(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |d| d.0)
}

/// `..pkg.module` from a folder to a module; `None` when they share no package.
fn relative(dir: &str, module: &str) -> Option<String> {
    let parts = |s: &str| s.split('/').filter(|p| !p.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let (d, m) = (parts(dir), parts(module));
    let common = d.iter().zip(&m).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return None;
    }
    Some(format!("{}{}", ".".repeat(d.len() - common + 1), m[common..].join(".")))
}

/// The line's indentation in front of a byte, and whether something else stands there.
fn before_on_line(text: &str, at: usize) -> (&str, bool) {
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let lead = &text[line..at];
    let indent = &lead[..lead.len() - lead.trim_start().len()];
    (indent, !lead.trim().is_empty())
}

/// The edit that takes some names out of an import and puts `add` behind it; with no name
/// left `add` stands in its place.
fn without(m: &Module, i: &Import, gone: &[usize], add: &str) -> Vec<(Range<usize>, String)> {
    let text = &m.text;
    if gone.len() == i.names.len() {
        return vec![(i.range.clone(), add.to_string())];
    }
    let mut out = Vec::new();
    for &k in gone {
        let own = &i.names[k].range;
        // With the comma behind it, or the one before the last names.
        let r = match i.names.get(k + 1) {
            Some(next) => own.start..next.range.start,
            None => {
                let kept = (0..k).rev().find(|j| !gone.contains(j)).map_or(own.start, |j| i.names[j].range.end);
                kept..own.end
            }
        };
        out.push((r, String::new()));
    }
    // Names in a row: one change.
    out.sort_by_key(|e| e.0.start);
    let mut joined: Vec<(Range<usize>, String)> = Vec::new();
    for e in out {
        match joined.last_mut().filter(|l| l.0.end >= e.0.start) {
            Some(l) => l.0.end = l.0.end.max(e.0.end),
            None => joined.push(e),
        }
    }
    if !add.is_empty() {
        let (indent, shared) = before_on_line(text, i.range.start);
        let rest = text[i.range.end..].split('\n').next().unwrap_or("").trim_start();
        let sep = if shared || rest.starts_with(';') { "; ".to_string() } else { format!("\n{indent}") };
        // A comment behind the statement stays with it.
        let at = if rest.starts_with('#') && !shared { i.range.end + text[i.range.end..].find('\n').unwrap_or(text.len() - i.range.end) } else { i.range.end };
        joined.push((at..at, format!("{sep}{add}")));
    }
    joined
}

// --- Modules ------------------------------------------------------------------------------

/// Files that get another place: folders and modules by their paths without the extension.
pub struct Relocation {
    /// `pkg/old`, a module or a folder.
    pub from: String,
    pub to: String,
    /// The one file whose own folder changes though its module does not: `mod.py` becomes
    /// `mod/__init__.py`, or the other way round. Its new path.
    pub package: Option<(String, String)>,
}

impl Relocation {
    fn module(&self, stem: &str) -> String {
        if stem == self.from {
            return self.to.clone();
        }
        match stem.strip_prefix(self.from.as_str()).filter(|r| r.starts_with('/')) {
            Some(rest) => format!("{}{rest}", self.to),
            None => stem.to_string(),
        }
    }

    fn folder(&self, file: &str) -> String {
        match &self.package {
            Some((old, new)) if old == file => folder(new).to_string(),
            _ if self.package.is_some() => folder(file).to_string(),
            // The file of a module that moves, or of a package.
            _ => {
                let own = file.strip_suffix(".pyi").or_else(|| file.strip_suffix(".py")).unwrap_or(file);
                if own == self.from {
                    folder(&self.to).to_string()
                } else {
                    self.module(folder(file))
                }
            }
        }
    }
}

/// What has to change in the project when files move; the paths are the old ones. The second
/// list: strings that may name the module.
pub fn relocate(p: &Project, r: &Relocation) -> (Edits, Vec<Left>) {
    let last = r.from.rsplit('/').next().unwrap_or("").to_string();
    // A file with a relative import need not name what moved: the moved ones are read whole.
    let inside: Vec<usize> = (0..p.len())
        .filter(|&f| r.package.as_ref().map_or_else(|| r.module(p.module_of(f)) != p.module_of(f) || r.folder(p.rel(f)) != folder(p.rel(f)), |(old, _)| old == p.rel(f)))
        .collect();
    let mut files: BTreeSet<usize> = inside.into_iter().collect();
    if r.package.is_none() {
        files.extend(p.scan(&[last.as_str()], |m| vec![m.file]));
    }
    let files: Vec<usize> = files.into_iter().collect();
    let found = p.each(&files, |f| {
        let m = p.module(f)?;
        let mut edits = Vec::new();
        let mut left = Vec::new();
        let (dir, new_dir) = (folder(p.rel(f)).to_string(), r.folder(p.rel(f)));
        let path = |module: &str, dots: usize| -> String {
            let abs = || p.dotted_path(module);
            if dots == 0 {
                return abs();
            }
            relative(&new_dir, module).unwrap_or_else(abs)
        };
        for i in imports(&m) {
            match &i.from {
                Some((at, dots, module)) => {
                    let Some(old) = p.resolve(f, *dots, module) else { continue };
                    let new = r.module(&old);
                    let mut moved = Vec::new();
                    let mut add = Vec::new();
                    for (k, n) in i.names.iter().enumerate() {
                        let whole = if old.is_empty() { n.what.clone() } else { format!("{old}/{}", n.what) };
                        // A module, and not a name of the package.
                        if r.module(&whole) == whole || !p.member(&old, &n.what).iter().any(|t| *t == Thing::Module(whole.clone())) {
                            continue;
                        }
                        let to = r.module(&whole);
                        let (parent, name) = to.rsplit_once('/').unwrap_or(("", &to));
                        if parent == new {
                            if name != n.what {
                                edits.extend(renamed_module(&m, &n.what, n, name));
                            }
                            continue;
                        }
                        moved.push(k);
                        let kept = n.alias.clone().unwrap_or_else(|| n.what.clone());
                        let item = if name == kept { name.to_string() } else { format!("{name} as {kept}") };
                        add.push(if parent.is_empty() { format!("import {item}") } else { format!("from {} import {item}", path(parent, *dots)) });
                    }
                    if !moved.is_empty() {
                        edits.extend(without(&m, &i, &moved, &add.join("\n")));
                    }
                    let written = &m.src_range(at);
                    let fresh = if *dots > 0 && (new_dir != dir || new != old) {
                        path(&new, *dots)
                    } else if *dots == 0 && new != old {
                        // As it was written: from the project's root, from `src`, …
                        path(&new, 0)
                    } else {
                        continue;
                    };
                    if fresh != written.split_whitespace().collect::<String>() && moved.len() < i.names.len().max(1) {
                        edits.push((at.clone(), fresh));
                    }
                }
                None => {
                    for n in &i.names {
                        let Some(old) = p.resolve(f, 0, &n.what) else { continue };
                        let new = r.module(&old);
                        if new == old {
                            continue;
                        }
                        let new = p.dotted_path(&new);
                        edits.push((n.what_range.clone(), new.clone()));
                        if n.alias.is_none() {
                            edits.extend(dotted_uses(&m, &n.what, &new));
                        }
                    }
                }
            }
        }
        let old_dotted = p.dotted_path(&r.from);
        if r.package.is_none() {
            for (s, at) in crate::uses::in_strings(&m, &last) {
                let text = crate::uses::content(&m, s);
                if s.kind() == "string" && old_dotted.contains('.') && (text == old_dotted || text.starts_with(&format!("{old_dotted}."))) {
                    left.push(Left { path: p.path(f), line: m.pos(at.start).line, at, why: "a string with the old name of the module".into() });
                }
            }
        }
        edits.sort_by_key(|e| (e.0.start, e.0.end));
        edits.dedup_by(|b, a| b.0.start < a.0.end || b.0 == a.0);
        Some(vec![(f, edits, left)])
    });
    let mut out = Edits::new();
    let mut left = Vec::new();
    for (f, e, l) in found {
        if !e.is_empty() {
            out.insert(f, e);
        }
        left.extend(l);
    }
    (out, left)
}

/// `from pkg import old` becomes `new`, with its uses; `new as old` where the file already has
/// something called so.
fn renamed_module(m: &Module, old: &str, n: &Imported, new: &str) -> Vec<(Range<usize>, String)> {
    if n.alias.is_some() {
        return vec![(n.what_range.clone(), new.to_string())];
    }
    let vars = m.variables(old);
    let Some(v) = vars.iter().find(|v| v.uses.iter().any(|u| u.range == n.what_range)) else { return Vec::new() };
    let alone = v.uses.iter().filter(|u| u.binds).count() == 1;
    let taken = !m.variables(new).is_empty();
    if taken || !alone {
        return vec![(n.what_range.clone(), format!("{new} as {old}"))];
    }
    v.uses.iter().map(|u| (u.range.clone(), new.to_string())).collect()
}

/// `a.b.c` in `a.b.c.name`, after `import a.b.c`.
fn dotted_uses(m: &Module, old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let first = old.split('.').next().unwrap_or("");
    let vars = m.variables(first);
    let mut out = Vec::new();
    for u in vars.iter().filter(|v| v.is_bound()).flat_map(|v| &v.uses).filter(|u| !u.binds) {
        let Some(mut n) = m.leaf(u.range.start) else { continue };
        for _ in 1..old.split('.').count() {
            match n.parent().filter(|p| p.kind() == "attribute") {
                Some(p) => n = p,
                None => break,
            }
        }
        if m.src(n).split_whitespace().collect::<String>() == old {
            out.push((n.byte_range(), new.to_string()));
        }
    }
    out
}

// --- Functions and classes ----------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Move {
    pub changes: Vec<Change>,
    /// The target when it is a new file.
    pub created: Option<(PathBuf, String)>,
    /// Files whose imports or uses changed, besides the two.
    pub updated: usize,
    pub left: Vec<Left>,
    /// The two modules import each other afterwards.
    pub circular: bool,
}

/// What a name the moved code uses needs in its new module.
enum Need {
    Line(String),
    /// Only for type checkers: under `if TYPE_CHECKING:`.
    Typing(String),
    /// The old module has it.
    Back,
}

impl Finder<'_> {
    /// Moves the top-level function or class whose name is at `at` to the module `target` (a
    /// project path to a `.py` file, new or not).
    pub async fn move_definition(&self, file: usize, at: usize, target: &str) -> Result<Move, String> {
        let p = self.project;
        let m = p.module(file).ok_or("the file cannot be read")?;
        let d = sig::definition_at(&m.tree, &m.text, at).filter(|d| d.top_level && d.name_range.start == at).ok_or("the definition is not where it was")?;
        let name = d.name.clone();
        let to = (0..p.len()).find(|&f| p.rel(f) == target);
        let t = to.and_then(|f| p.module(f));
        if to.is_some() && t.is_none() {
            return Err("the target cannot be read".into());
        }
        let src_stem = p.module_of(file).to_string();
        let dst_stem = crate::project::stem(target).to_string();
        let dst_dir = folder(target).to_string();
        let old_target_import = |t: &Module| {
            imports(t).into_iter().filter(|i| i.from.as_ref().is_some_and(|(_, dots, module)| p.resolve(t.file, *dots, module).as_deref() == Some(&src_stem))).collect::<Vec<_>>()
        };
        if let Some(t) = &t {
            let theirs = t.variables(&name).iter().any(|v| {
                v.kind == ScopeKind::Module
                    && v.uses.iter().filter(|u| u.binds).any(|u| !old_target_import(t).iter().any(|i| i.range.contains(&u.range.start)))
            });
            if theirs {
                return Err(format!("{target} already has '{name}'"));
            }
        }
        let related = |a: &str, b: &str| a.split('/').next() == b.split('/').next() && a.contains('/');
        let uses_dots = |m: &Module| imports(m).iter().any(|i| i.from.as_ref().is_some_and(|f| f.1 > 0));
        let mut edits: BTreeMap<usize, Vec<(Range<usize>, String)>> = BTreeMap::new();

        // --- What the code needs where it goes.
        let block_range = d.range.clone();
        let mut lines: BTreeSet<String> = BTreeSet::new();
        let mut typing: BTreeSet<String> = BTreeSet::new();
        let mut back: BTreeSet<String> = BTreeSet::new();
        let absolute = !(uses_dots(&m) || t.as_ref().is_some_and(|t| uses_dots(t))) || !related(p.rel(file), target);
        let from_dst = |stem: &str, absolute: bool| if absolute { p.dotted_path(stem) } else { relative(&dst_dir, stem).unwrap_or_else(|| p.dotted_path(stem)) };
        let mut used: Vec<String> = sig::names_in(&m.tree, &m.text, block_range.clone()).into_iter().filter(|n| *n != name).collect();
        used.sort();
        for n in &used {
            let vars = m.variables(n);
            // The module's name, used in the block and bound outside of it.
            let Some(v) = vars.iter().find(|v| v.kind == ScopeKind::Module && v.uses.iter().any(|u| block_range.contains(&u.range.start))) else { continue };
            let bound: Vec<Node> = v.uses.iter().filter(|u| u.binds && !block_range.contains(&u.range.start)).filter_map(|u| m.leaf(u.range.start)).collect();
            if bound.is_empty() {
                // From `import *`: the old module has it all the same.
                if !p.global(file, n).is_empty() {
                    back.insert(n.clone());
                }
                continue;
            }
            let need = self.need(&m, n, &bound, &|dots, module| match p.resolve(file, dots, module) {
                Some(stem) if dots > 0 || stem == dst_stem => (from_dst(&stem, dots == 0), stem == dst_stem),
                _ => (format!("{}{module}", ".".repeat(dots)), false),
            });
            // The target may have the name: the same thing, or another one.
            if let Some(t) = &t {
                let theirs = t.variables(n).iter().any(|v| v.kind == ScopeKind::Module && v.is_bound());
                if theirs {
                    let (a, b) = (p.global(file, n), p.global(t.file, n));
                    let own_import = p.global(t.file, n).iter().all(|x| matches!(x, Thing::Name { file: f, .. } if *f == t.file)) && b.is_empty();
                    if a == b || own_import {
                        continue;
                    }
                    return Err(format!("'{n}', which the code uses, is something else in {target}"));
                }
            }
            match need {
                Some(Need::Line(l)) => {
                    lines.insert(l);
                }
                Some(Need::Typing(l)) => {
                    typing.insert(l);
                }
                Some(Need::Back) => {
                    back.insert(n.clone());
                }
                None => {}
            }
        }
        if !back.is_empty() {
            let names = back.iter().cloned().collect::<Vec<_>>().join(", ");
            lines.insert(format!("from {} import {names}\n", from_dst(&src_stem, absolute)));
        }
        // The code itself, with the relative imports inside it.
        let mut own: Vec<(Range<usize>, String)> = Vec::new();
        for i in imports(&m).iter().filter(|i| block_range.contains(&i.range.start)) {
            if let Some((r, dots, module)) = i.from.as_ref().filter(|f| f.1 > 0) {
                if let Some(stem) = p.resolve(file, *dots, module) {
                    own.push((r.start - block_range.start..r.end - block_range.start, from_dst(&stem, false)));
                }
            }
        }
        let mut block = crate::rename::apply(&m.text[block_range.clone()], &own).ok_or("the changes overlap")?;
        if !block.ends_with('\n') {
            block.push('\n');
        }

        // --- The old module.
        let cut = sig::removal_range(&m.text, block_range.clone());
        let spaces = self.global(file, &name).await;
        let outside = |r: &Range<usize>| !(block_range.start <= r.start && r.end <= block_range.end);
        let still = spaces.iter().any(|u| u.file == file && u.why.is_none() && outside(&u.range));
        let mut own_edits = vec![(cut.clone(), String::new())];
        if still {
            let line = format!("from {} import {name}\n", if absolute { p.dotted_path(&dst_stem) } else { relative(folder(p.rel(file)), &dst_stem).unwrap_or_else(|| p.dotted_path(&dst_stem)) });
            own_edits.push(self.placed(&m.text, &line));
        }
        edits.insert(file, own_edits);
        let circular = still && !back.is_empty();

        // --- Everybody else.
        let mut left = Vec::new();
        let mut files: Vec<usize> = spaces.iter().filter(|u| u.why.is_none()).map(|u| u.file).filter(|f| *f != file && Some(*f) != to).collect();
        files.dedup();
        let mut updated = 0;
        for f in files {
            let Some(o) = p.module(f) else { continue };
            let new_module = |dots: usize| if dots == 0 { p.dotted_path(&dst_stem) } else { relative(folder(p.rel(f)), &dst_stem).unwrap_or_else(|| p.dotted_path(&dst_stem)) };
            let mut e = Vec::new();
            for i in imports(&o) {
                let Some((_, dots, _)) = i.from.as_ref().filter(|(_, dots, module)| p.resolve(f, *dots, module).as_deref() == Some(&src_stem)) else { continue };
                let gone: Vec<usize> = i.names.iter().enumerate().filter(|(_, n)| n.what == name).map(|(k, _)| k).collect();
                let items: Vec<String> = gone.iter().map(|&k| i.names[k].alias.as_ref().map_or(name.clone(), |a| format!("{name} as {a}"))).collect();
                if gone.is_empty() {
                    // `from m import *` that the name came through.
                    if i.names.is_empty() && spaces.iter().any(|u| u.file == f && u.why.is_none()) && !still {
                        e.push(self.placed(&o.text, &format!("from {} import {name}\n", new_module(*dots))));
                    }
                    continue;
                }
                e.extend(without(&o, &i, &gone, &format!("from {} import {}", new_module(*dots), items.join(", "))));
            }
            e.extend(self.through_module(&o, &name, &src_stem, &dst_stem, still, &mut left));
            if !e.is_empty() {
                updated += 1;
                edits.insert(f, e);
            }
        }
        for u in spaces.iter().filter(|u| u.why == Some(Why::String)) {
            if let Some(o) = p.module(u.file) {
                left.push(Left { path: p.path(u.file), line: o.pos(u.range.start).line, at: u.range.clone(), why: "a string that may name it".into() });
            }
        }

        // --- The new module.
        let future = m.text.contains("from __future__ import annotations");
        let mut created = None;
        match &t {
            Some(t) => {
                if future && !t.text.contains("from __future__ import annotations") && (block.contains("->") || block.contains(':')) {
                    left.push(Left {
                        path: p.path(file),
                        line: m.pos(d.name_range.start).line,
                        at: d.name_range.clone(),
                        why: format!("its annotations are not evaluated here (from __future__ import annotations), and are in {target}"),
                    });
                }
                let mut e = Vec::new();
                for i in old_target_import(t) {
                    let gone: Vec<usize> = i.names.iter().enumerate().filter(|(_, n)| n.what == name && n.alias.is_none()).map(|(k, _)| k).collect();
                    if i.names.iter().any(|n| n.what == name && n.alias.is_some()) {
                        return Err(format!("{target} imports '{name}' under another name"));
                    }
                    if gone.is_empty() {
                        continue;
                    }
                    let whole_line = gone.len() == i.names.len() && !before_on_line(&t.text, i.range.start).1;
                    if whole_line {
                        let end = t.text[i.range.end..].find('\n').map_or(t.text.len(), |x| i.range.end + x + 1);
                        let start = i.range.start - before_on_line(&t.text, i.range.start).0.len();
                        e.push((start..end, String::new()));
                    } else {
                        e.extend(without(t, &i, &gone, ""));
                    }
                }
                e.sort_by_key(|x| x.0.start);
                let mut text = crate::rename::apply(&t.text, &e).ok_or("the changes overlap")?;
                if !t.text.starts_with('\n') {
                    // The import at the top went.
                    text = text.trim_start_matches('\n').to_string();
                }
                for l in &lines {
                    let (r, s) = self.placed(&text, l);
                    text.replace_range(r, &s);
                }
                text = with_typing(text, &typing);
                let gap = match text.as_str() {
                    x if x.trim().is_empty() => "",
                    x if x.ends_with("\n\n") => "\n",
                    x if x.ends_with('\n') => "\n\n",
                    _ => "\n\n\n",
                };
                edits.insert(t.file, vec![(0..t.text.len(), format!("{text}{gap}{block}"))]);
            }
            None => {
                let mut text = String::new();
                if future {
                    text.push_str("from __future__ import annotations\n\n");
                }
                let mut head = String::new();
                for l in &lines {
                    let (r, s) = self.placed(&head, l);
                    head.replace_range(r, &s);
                }
                text.push_str(&with_typing(head, &typing));
                if !text.is_empty() {
                    text.push_str(if text.ends_with("\n\n") { "\n" } else { "\n\n" });
                }
                text.push_str(&block);
                if !syntax::parse_full(syntax::Lang::Python, &text, None).is_some_and(|t| !t.root_node().has_error()) && !m.tree.root_node().has_error() {
                    return Err("the new file would not be valid Python".into());
                }
                created = Some((p.root().join(target), text));
            }
        }
        for v in edits.values_mut() {
            v.sort_by_key(|e| (e.0.start, e.0.end));
        }
        let changes = changes(p, &edits).map_err(|f| format!("{} would not be valid Python afterwards", f.display()))?;
        Ok(Move { changes, created, updated, left, circular })
    }

    fn placed(&self, text: &str, line: &str) -> (Range<usize>, String) {
        index::imports::place(text, line.trim_end(), &|top| self.project.resolve_top(top).is_some())
    }

    /// The import that gives the moved code a name of its old module.
    fn need(&self, m: &Module, name: &str, bound: &[Node], module_of: &dyn Fn(usize, &str) -> (String, bool)) -> Option<Need> {
        let [one] = bound else { return Some(Need::Back) };
        let line = match binding(*one, &m.text) {
            Binding::From { dots, module, name: what, alias } => {
                let (module, target) = module_of(dots, &module);
                if target {
                    return None;
                }
                format!("from {module} import {what}{}\n", if alias { format!(" as {name}") } else { String::new() })
            }
            Binding::Import { module, alias } => format!("import {module}{}\n", if alias { format!(" as {name}") } else { String::new() }),
            _ => return Some(Need::Back),
        };
        let mut cur = *one;
        while let Some(p) = cur.parent() {
            match p.kind() {
                "module" => return Some(Need::Line(line)),
                "if_statement" => {
                    let typing = p.child_by_field_name("condition").is_some_and(|c| m.src(c).ends_with("TYPE_CHECKING"));
                    return Some(if typing { Need::Typing(line) } else { Need::Back });
                }
                "try_statement" | "with_statement" | "for_statement" | "while_statement" | "match_statement" => return Some(Need::Back),
                _ => cur = p,
            }
        }
        Some(Need::Line(line))
    }

    /// `core.name` where `core` is the old module: through the new one.
    fn through_module(&self, o: &Module, name: &str, src: &str, dst: &str, still: bool, left: &mut Vec<Left>) -> Vec<(Range<usize>, String)> {
        let p = self.project;
        let mut out = Vec::new();
        let (parent, last) = dst.rsplit_once('/').unwrap_or(("", dst));
        let mut lines: BTreeSet<String> = BTreeSet::new();
        for n in occurrences(o, name) {
            let Some(e) = object_of(n) else { continue };
            if !matches!(e.kind(), "identifier" | "attribute") || !p.eval(o, e).contains(&Thing::Module(src.to_string())) {
                continue;
            }
            let mut why = |why: String| left.push(Left { path: p.path(o.file), line: o.pos(n.start_byte()).line, at: n.byte_range(), why });
            let dotted = p.dotted_path(dst);
            if e.kind() == "attribute" {
                // `import pkg.old`, `pkg.old.name`.
                out.push((e.byte_range(), dotted.clone()));
                lines.insert(format!("import {dotted}\n"));
                continue;
            }
            let have: HashSet<Thing> = p.global(o.file, last).into_iter().collect();
            let is_it = have.contains(&Thing::Module(dst.to_string()));
            if !is_it && (!have.is_empty() || !o.variables(last).is_empty()) {
                if !still {
                    why(format!("'{last}' is something else here"));
                }
                continue;
            }
            if self.shadowed(o, n.start_byte(), last) {
                why(format!("'{last}' is something else here"));
                continue;
            }
            out.push((e.byte_range(), last.to_string()));
            if !is_it {
                lines.insert(if parent.is_empty() { format!("import {last}\n") } else { format!("from {} import {last}\n", p.dotted_path(parent)) });
            }
        }
        // One place may take several lines.
        let mut at: BTreeMap<usize, (Range<usize>, String)> = BTreeMap::new();
        for l in lines {
            if imports(o).iter().any(|i| i.from.is_none() && i.names.iter().any(|n| n.alias.is_none() && format!("import {}\n", n.what) == l)) {
                continue;
            }
            let (r, s) = self.placed(&o.text, &l);
            at.entry(r.start).and_modify(|e| e.1.push_str(&s)).or_insert((r, s));
        }
        out.extend(at.into_values());
        out
    }
}

/// The text with imports for type checkers only: in the block it has for them, or a new one
/// after the imports.
fn with_typing(mut text: String, lines: &BTreeSet<String>) -> String {
    let missing: Vec<&String> = lines.iter().filter(|l| !text.lines().any(|t| t.trim() == l.trim())).collect();
    if missing.is_empty() {
        return text;
    }
    let body: String = missing.iter().map(|l| format!("    {l}")).collect();
    for head in ["if TYPE_CHECKING:\n", "if typing.TYPE_CHECKING:\n"] {
        if let Some(i) = text.find(head).filter(|&i| i == 0 || text[..i].ends_with('\n')) {
            text.insert_str(i + head.len(), &body);
            return text;
        }
    }
    if !text.contains("import TYPE_CHECKING") {
        let (r, s) = index::imports::place(&text, "from typing import TYPE_CHECKING", &|_| false);
        text.replace_range(r, &s);
    }
    let row = syntax::parse_full(syntax::Lang::Python, &text, None).map_or(text.len(), |t| sig::import_row_byte(&t, &text));
    text.insert_str(row, &format!("\nif TYPE_CHECKING:\n{body}"));
    text
}
