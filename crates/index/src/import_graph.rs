//! Which files of a project import which: the project diagram. The imports are read from the text
//! of the files in the project's list (Python, JavaScript and TypeScript) and only those that
//! lead to another file of the list are kept.

use crate::imports::is_stdlib;
use project::FileList;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Bigger files are data or bundles.
const MAX_FILE: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Import {
    /// Indexes into [`ImportGraph::files`].
    pub from: u32,
    pub to: u32,
    /// Only under `if TYPE_CHECKING:`, as `import type` or inside functions: it does not run
    /// while the file is imported, so it closes no cycle.
    pub late: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportGraph {
    /// Code files by their path in the project, sorted.
    pub files: Vec<String>,
    /// Sorted, one per pair of files.
    pub imports: Vec<Import>,
}

fn is_python(f: &str) -> bool {
    f.ends_with(".py") || f.ends_with(".pyi")
}

fn is_script(f: &str) -> bool {
    [".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts", ".vue", ".svelte"].iter().any(|e| f.ends_with(e)) && !f.ends_with(".min.js")
}

/// Whether the map has this file.
pub fn is_code(f: &str) -> bool {
    is_python(f) || is_script(f)
}

/// Reads the imports of every code file in `list`. `roots` are the project's source folders,
/// relative to it. Stops early when `cancel` is set.
pub fn import_graph(list: &FileList, roots: &[String], cancel: &AtomicBool) -> ImportGraph {
    let files: Vec<String> = list.files.iter().filter(|f| is_code(f)).cloned().collect();
    let modules = Modules::new(&files, roots);
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, usize::from).min(8);
    let mut imports: Vec<Import> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    while !cancel.load(Ordering::Relaxed) {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(f) = files.get(i) else { break };
                        let path = list.root.join(f);
                        if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_FILE) {
                            continue;
                        }
                        let Ok(bytes) = std::fs::read(&path) else { continue };
                        let text = String::from_utf8_lossy(&bytes);
                        let mut add = |to: Option<u32>, late: bool| out.extend(to.filter(|t| *t != i as u32).map(|to| Import { from: i as u32, to, late }));
                        if is_python(f) {
                            for m in python_imports(&text) {
                                modules.targets(f, &m).into_iter().for_each(|t| add(Some(t), m.late));
                            }
                        } else {
                            for (spec, late) in script_imports(&text) {
                                add(script_target(&spec, &path, &list.root, &modules), late);
                            }
                        }
                    }
                    out
                })
            })
            .collect();
        threads.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
    });
    // An import that also runs is not only for types: `false` sorts first.
    imports.sort_unstable();
    imports.dedup_by_key(|i| (i.from, i.to));
    ImportGraph { files, imports }
}

fn script_target(spec: &str, from: &Path, root: &Path, modules: &Modules) -> Option<u32> {
    // A package of node_modules is not looked up on the disk.
    if !(spec.starts_with(['.', '/', '@', '~', '#']) || spec.contains('/')) {
        return None;
    }
    let found = project::jsmod::resolve(spec, from, root)?;
    let rel = clean(&found.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/"))?;
    modules.by_path.get(rel.as_str()).copied()
}

/// `a/./b/../c` as `a/c`; None when it leaves the project.
fn clean(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            p => out.push(p),
        }
    }
    Some(out.join("/"))
}

/// The files by the names they are imported with.
struct Modules<'a> {
    by_path: HashMap<&'a str, u32>,
    /// `pkg/mod` and `pkg` (its `__init__`).
    python: HashMap<&'a str, u32>,
    roots: Vec<&'a str>,
}

impl<'a> Modules<'a> {
    fn new(files: &'a [String], roots: &'a [String]) -> Self {
        let by_path = files.iter().enumerate().map(|(i, f)| (f.as_str(), i as u32)).collect();
        let mut python = HashMap::new();
        for (i, f) in files.iter().enumerate().filter(|(_, f)| is_python(f)) {
            let stub = f.ends_with(".pyi");
            let stem = f.trim_end_matches(".pyi").trim_end_matches(".py");
            let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
            // The code, not its stub.
            if !stub || !python.contains_key(stem) {
                python.insert(stem, i as u32);
            }
        }
        let mut all: Vec<&str> = roots.iter().map(String::as_str).chain(["", "src"]).collect();
        all.dedup();
        Self { by_path, python, roots: all }
    }

    fn module(&self, dir: &str, dotted: &str) -> Option<u32> {
        let path = dotted.replace('.', "/");
        let full = match (dir.is_empty(), path.is_empty()) {
            (true, _) => path,
            (_, true) => dir.to_string(),
            _ => format!("{dir}/{path}"),
        };
        self.python.get(full.as_str()).copied()
    }

    /// The files one import statement of `file` reads.
    fn targets(&self, file: &str, m: &PyImport) -> Vec<u32> {
        let dir = file.rsplit_once('/').map_or("", |d| d.0);
        if m.dots > 0 {
            let mut base = dir;
            for _ in 1..m.dots {
                if base.is_empty() {
                    return Vec::new();
                }
                base = base.rsplit_once('/').map_or("", |d| d.0);
            }
            return self.names(base, m);
        }
        for root in &self.roots {
            let found = self.names(root, m);
            if !found.is_empty() {
                return found;
            }
        }
        // A folder of its own in a bigger repository (`backend/app/…` with `import app.x`), or a
        // script next to its module. The standard library wins there.
        if is_stdlib(m.module.split('.').next().unwrap_or("")) {
            return Vec::new();
        }
        let mut base = dir;
        while !base.is_empty() {
            let found = self.names(base, m);
            if !found.is_empty() {
                return found;
            }
            base = base.rsplit_once('/').map_or("", |d| d.0);
        }
        Vec::new()
    }

    /// `from module import a, b`: the modules `module.a`, `module.b` where they are ones, else
    /// `module`; `import a.b.c`: the longest part that is a module.
    fn names(&self, root: &str, m: &PyImport) -> Vec<u32> {
        let mut out = Vec::new();
        let base = self.module(root, &m.module);
        for n in &m.names {
            let dotted = if m.module.is_empty() { n.clone() } else { format!("{}.{n}", m.module) };
            out.extend(self.module(root, &dotted).or(base));
        }
        if m.names.is_empty() {
            let mut module = m.module.as_str();
            while !module.is_empty() {
                if let Some(t) = self.module(root, module) {
                    out.push(t);
                    break;
                }
                module = module.rsplit_once('.').map_or("", |d| d.0);
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct PyImport {
    /// Leading dots of a relative import.
    dots: usize,
    module: String,
    /// What `from … import` names; empty for `import …`.
    names: Vec<String>,
    late: bool,
}

/// The import statements of a Python source, also those inside functions. Strings and
/// comments are skipped: a docstring may show an import.
fn python_imports(text: &str) -> Vec<PyImport> {
    let mut out = Vec::new();
    // The indent of an `if TYPE_CHECKING:` or a function that is open.
    let mut later: Option<usize> = None;
    for line in LogicalLines::new(text) {
        let indent = line.len() - line.trim_start().len();
        let code = line.trim();
        if code.is_empty() {
            continue;
        }
        if later.is_some_and(|t| indent <= t) {
            later = None;
        }
        if code.starts_with("if ") && code.contains("TYPE_CHECKING") && !code.contains(" not ") && code.ends_with(':') {
            later.get_or_insert(indent);
            continue;
        }
        if later.is_none() && (code.starts_with("def ") || code.starts_with("async def ")) {
            later = Some(indent);
            continue;
        }
        let late = later.is_some();
        // `try: import a`, `a = 1; import b`.
        for part in code.split(';').map(|p| p.trim().trim_start_matches("try:").trim_start_matches("else:").trim()) {
            let ident = |s: &&str| !s.is_empty() && s.chars().all(|c| c == '_' || c == '.' || c.is_alphanumeric());
            let first = |s: &str| s.split_whitespace().next().unwrap_or("").to_string();
            if let Some(rest) = part.strip_prefix("import ") {
                for m in rest.split(',').map(first).filter(|m| ident(&m.as_str())) {
                    out.push(PyImport { module: m, late, ..Default::default() });
                }
            } else if let Some((module, names)) = part.strip_prefix("from ").or_else(|| part.strip_prefix("from.").map(|_| &part[4..])).and_then(split_import) {
                let module = module.trim();
                let dots = module.chars().take_while(|c| *c == '.').count();
                let name = module[dots..].trim();
                if !(name.is_empty() || ident(&name)) || (dots == 0 && name.is_empty()) {
                    continue;
                }
                let names: Vec<String> = names.trim().trim_matches(['(', ')']).split(',').map(first).filter(|n| ident(&n.as_str()) || n == "*").collect();
                if !names.is_empty() {
                    out.push(PyImport { dots, module: name.to_string(), names, late });
                }
            }
        }
    }
    out
}

/// `x.importer import a` at its `import`, which stands between spaces, or after a dot.
fn split_import(rest: &str) -> Option<(&str, &str)> {
    let mut at = rest.match_indices("import").map(|(i, _)| i);
    let i = at.find(|&i| rest[..i].ends_with([' ', '\t', '.']) && rest[i + 6..].starts_with([' ', '\t', '(', '*']))?;
    Some((&rest[..i], &rest[i + 6..]))
}

/// Lines of Python code with strings and comments left out, and joined where a bracket or a
/// backslash continues them.
struct LogicalLines<'a> {
    b: &'a [u8],
    text: &'a str,
    at: usize,
}

impl<'a> LogicalLines<'a> {
    fn new(text: &'a str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Self { b: text.as_bytes(), text, at: 0 }
    }
}

impl Iterator for LogicalLines<'_> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        if self.at >= self.b.len() {
            return None;
        }
        let mut out = String::new();
        let (mut depth, mut from) = (0usize, self.at);
        let mut i = self.at;
        while i < self.b.len() {
            match self.b[i] {
                b'\n' if depth == 0 => {
                    out.push_str(&self.text[from..i]);
                    self.at = i + 1;
                    return Some(out);
                }
                b'#' => {
                    out.push_str(&self.text[from..i]);
                    i = memchr::memchr(b'\n', &self.b[i..]).map_or(self.b.len(), |n| i + n);
                    from = i;
                    continue;
                }
                b'\\' if matches!(self.b.get(i + 1), Some(b'\n' | b'\r')) => {
                    out.push_str(&self.text[from..i]);
                    i += if self.b[i + 1] == b'\r' && self.b.get(i + 2) == Some(&b'\n') { 3 } else { 2 };
                    from = i;
                    continue;
                }
                b'\'' | b'"' => {
                    out.push_str(&self.text[from..i]);
                    out.push('\'');
                    i = crate::usages::skip_string(self.b, i).max(i + 1);
                    from = i;
                    continue;
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        out.push_str(&self.text[from.min(self.text.len())..]);
        self.at = self.b.len();
        Some(out)
    }
}

/// The modules a JavaScript or TypeScript source imports, and whether only for their types.
fn script_imports(text: &str) -> Vec<(String, bool)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = memchr::memchr(b'\n', &b[i..]).map_or(b.len(), |n| i + n),
            b'/' if b.get(i + 1) == Some(&b'*') => i = memchr::memmem::find(&b[i + 2..], b"*/").map_or(b.len(), |n| i + 2 + n + 2),
            q @ (b'\'' | b'"' | b'`') => {
                let mut j = i + 1;
                while j < b.len() && b[j] != q && (q == b'`' || b[j] != b'\n') {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let j = j.min(b.len());
                if let (Some(spec), Some(late)) = (text.get(i + 1..j), imported(&b[..i])) {
                    if !spec.is_empty() && spec.len() < 300 && !spec.contains("${") {
                        out.push((spec.to_string(), late));
                    }
                }
                i = j + 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// Whether the string after `before` is a module: `from "x"`, `import "x"`, `import("x")`,
/// `require("x")`. The value: only its types are (`import type … from`).
fn imported(before: &[u8]) -> Option<bool> {
    let trim = |b: &[u8]| b.len() - b.iter().rev().take_while(|c| c.is_ascii_whitespace()).count();
    let word = |b: &[u8], w: &str| b.ends_with(w.as_bytes()) && !b[..b.len() - w.len()].last().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'.'));
    let b = &before[..trim(before)];
    if let Some(call) = b.strip_suffix(b"(") {
        let call = &call[..trim(call)];
        return (word(call, "require") || word(call, "import")).then_some(false);
    }
    if word(b, "import") {
        return Some(false);
    }
    if !word(b, "from") {
        return None;
    }
    // Back to the `import` or `export` of this statement.
    let from = b.len().saturating_sub(4000);
    let head = &b[from..];
    let start = memchr::memmem::rfind(head, b"import").max(memchr::memmem::rfind(head, b"export"))?;
    let rest = &head[start + 6..];
    let rest = &rest[rest.iter().take_while(|c| c.is_ascii_whitespace()).count()..];
    Some(rest.strip_prefix(b"type").is_some_and(|r| r.first().is_some_and(|c| c.is_ascii_whitespace() || *c == b'{')))
}

/// The groups of nodes that reach each other (import cycles): each node's group, or None when
/// it is in no cycle. Tarjan's algorithm without recursion.
pub fn cycles(nodes: usize, edges: &[(usize, usize)]) -> Vec<Option<usize>> {
    let mut out = vec![Vec::new(); nodes];
    edges.iter().filter(|(a, b)| a != b).for_each(|&(a, b)| out[a].push(b));
    const NEW: usize = usize::MAX;
    let (mut index, mut low) = (vec![NEW; nodes], vec![0; nodes]);
    let (mut on_stack, mut stack) = (vec![false; nodes], Vec::new());
    let mut group = vec![None; nodes];
    let (mut count, mut groups) = (0, 0);
    for start in 0..nodes {
        if index[start] != NEW {
            continue;
        }
        let mut work = vec![(start, 0)];
        while let Some(&mut (n, ref mut k)) = work.last_mut() {
            if *k == 0 {
                (index[n], low[n]) = (count, count);
                count += 1;
                stack.push(n);
                on_stack[n] = true;
            }
            if let Some(&to) = out[n].get(*k) {
                *k += 1;
                if index[to] == NEW {
                    work.push((to, 0));
                } else if on_stack[to] {
                    low[n] = low[n].min(index[to]);
                }
                continue;
            }
            work.pop();
            if let Some(&(p, _)) = work.last() {
                low[p] = low[p].min(low[n]);
            }
            if low[n] == index[n] {
                let from = stack.iter().rposition(|&x| x == n).unwrap_or(0);
                let members = stack.split_off(from);
                members.iter().for_each(|&m| on_stack[m] = false);
                if members.len() > 1 {
                    members.iter().for_each(|&m| group[m] = Some(groups));
                    groups += 1;
                }
            }
        }
    }
    group
}

/// The map at one level: what is directly in `folder`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Level {
    pub nodes: Vec<LevelNode>,
    /// Between `nodes`: (from, to, imports, only for types).
    pub links: Vec<(usize, usize, usize, bool)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LevelNode {
    /// In the project; of a folder without a slash at the end.
    pub path: String,
    /// Code files in a folder; 0 for a file.
    pub files: usize,
}

impl ImportGraph {
    fn range(&self, folder: &str) -> std::ops::Range<usize> {
        if folder.is_empty() {
            return 0..self.files.len();
        }
        let prefix = format!("{folder}/");
        let from = self.files.partition_point(|f| f.as_str() < prefix.as_str());
        from..from + self.files[from..].partition_point(|f| f.starts_with(&prefix))
    }

    /// How many code files `folder` holds.
    pub fn count(&self, folder: &str) -> usize {
        self.range(folder).len()
    }

    /// `folder`, or the folder in it that holds everything: `src/app` rather than `src`.
    pub fn descend(&self, folder: &str) -> String {
        let files = &self.files[self.range(folder)];
        let (Some(first), Some(last)) = (files.first(), files.last()) else { return folder.to_string() };
        // Sorted: what the first and the last share, all share.
        let shared: usize = first.split_inclusive('/').zip(last.split_inclusive('/')).take_while(|(a, b)| a == b && a.ends_with('/')).map(|(a, _)| a.len()).sum();
        first[..shared].trim_end_matches('/').to_string()
    }

    /// Every file under `folder` as a node of its own.
    pub fn files_level(&self, folder: &str) -> Level {
        let r = self.range(folder);
        self.level(folder, |i| i - r.start, |i| LevelNode { path: self.files[i].clone(), files: 0 })
    }

    /// The folders and files directly in `folder`, a folder standing for all it holds.
    pub fn folder_level(&self, folder: &str) -> Level {
        let r = self.range(folder);
        let skip = if folder.is_empty() { 0 } else { folder.len() + 1 };
        let mut ids: BTreeMap<&str, usize> = BTreeMap::new();
        let mut of = Vec::with_capacity(r.len());
        for f in &self.files[r.clone()] {
            let entry = f[skip..].find('/').map_or(f.as_str(), |n| &f[..skip + n]);
            let next = ids.len();
            of.push(*ids.entry(entry).or_insert(next));
        }
        let start = r.start;
        self.level(
            folder,
            |i| of[i - start],
            |i| {
                let f = &self.files[i];
                match f[skip..].find('/') {
                    Some(n) => LevelNode { path: f[..skip + n].to_string(), files: 0 },
                    None => LevelNode { path: f.clone(), files: 0 },
                }
            },
        )
    }

    fn level(&self, folder: &str, id: impl Fn(usize) -> usize, node: impl Fn(usize) -> LevelNode) -> Level {
        let r = self.range(folder);
        let mut nodes: Vec<Option<LevelNode>> = Vec::new();
        for i in r.clone() {
            let k = id(i);
            if nodes.len() <= k {
                nodes.resize(k + 1, None);
            }
            let n = nodes[k].get_or_insert_with(|| node(i));
            if n.path != self.files[i] {
                n.files += 1;
            }
        }
        let mut links: BTreeMap<(usize, usize), (usize, bool)> = BTreeMap::new();
        for i in &self.imports {
            let (a, b) = (i.from as usize, i.to as usize);
            if r.contains(&a) && r.contains(&b) {
                let (a, b) = (id(a), id(b));
                if a != b {
                    let l = links.entry((a, b)).or_insert((0, true));
                    *l = (l.0 + 1, l.1 && i.late);
                }
            }
        }
        Level { nodes: nodes.into_iter().flatten().collect(), links: links.into_iter().map(|((a, b), (n, t))| (a, b, n, t)).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn py(text: &str) -> Vec<String> {
        python_imports(text)
            .into_iter()
            .map(|i| format!("{}{}{}{}", ".".repeat(i.dots), i.module, if i.names.is_empty() { String::new() } else { format!(":{}", i.names.join(",")) }, if i.late { "?" } else { "" }))
            .collect()
    }

    #[test]
    fn python_statements() {
        assert_eq!(py("import a.b as c, d\nfrom x import (  # why\n  y as z,\n  w,\n)\nfrom . import q\nfrom ..up.er import *\n"), ["a.b", "d", "x:y,w", ".:q", "..up.er:*"]);
        assert_eq!(py("\u{feff}import a\r\nif x:\r\n\tfrom b import c\r\n"), ["a", "b:c"]);
        assert_eq!(py("from a \\\n import b\nimport c; import d\ntry: import e\n"), ["a:b", "c", "d", "e"]);
        // In strings, comments and names that only look like it.
        assert_eq!(py("'''\nimport no\n'''\n# import no\nx = \"import no\"\nimportant = 1\nfrom_x = 2\nimport_module('no')\nyield from importer\n"), Vec::<String>::new());
        assert_eq!(py("if TYPE_CHECKING:\n    import a\n    from b import c\nimport d\nif not TYPE_CHECKING:\n    import e\n"), ["a?", "b:c?", "d", "e"]);
        assert_eq!(py("def f():\n    import a\nclass K:\n    import b\n    async def g(self,\n  x):\n        if x:\n            import c\n    import d\nimport e\n"), ["a?", "b", "c?", "d", "e"]);
        // Unfinished text.
        for t in ["from", "from x", "from x import", "from x import (", "import", "import (", "'''", "\\", "from . import"] {
            py(t);
        }
        assert_eq!(py("from importlib import a\nfrom .importer import b\nfrom.x import c\nfrom .import d"), ["importlib:a", ".importer:b", ".x:c", ".:d"]);
    }

    #[test]
    fn script_statements() {
        let s = "import a from './a'\nimport './b.css'\nimport { x,\n y } from \"../c\"\nexport * from './d'\nconst e = require('./e'), f = await import(`./f`)\nimport type { T } from './g'\n// from './no'\nconst s = 'x'; const from = './no'\nArray.from('no'); import('./' + x)";
        let got: Vec<String> = script_imports(s).into_iter().map(|(m, t)| if t { format!("{m}?") } else { m }).collect();
        assert_eq!(got, ["./a", "./b.css", "../c", "./d", "./e", "./f", "./g?", "./"]);
        script_imports("import 'x");
        script_imports("from '\\");
    }

    fn project(name: &str, files: &[(&str, &str)]) -> (std::path::PathBuf, FileList) {
        let dir = std::env::temp_dir().join(format!("litebrisk-map-{name}-{}", std::process::id()));
        for (f, text) in files {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let list = FileList::scan(&dir);
        (dir, list)
    }

    fn pairs(g: &ImportGraph) -> Vec<String> {
        g.imports.iter().map(|i| format!("{} -> {}{}", g.files[i.from as usize], g.files[i.to as usize], if i.late { " ?" } else { "" })).collect()
    }

    #[test]
    fn a_project() {
        let (dir, list) = project(
            "py",
            &[
                ("main.py", "from app import models, missing\nimport app.services.pay\nimport os, types\n"),
                ("app/__init__.py", ""),
                ("app/models.py", "from .services import pay\n"),
                ("app/services/__init__.py", "from . import pay\n"),
                ("app/services/pay.py", "from ..models import User\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import main\n"),
                ("app/types.py", ""),
                ("back end/core/a.py", "import core.b\nfrom b import x\nimport types\n"),
                ("back end/core/b.py", ""),
                ("back end/core/types.py", ""),
                ("web/ш.ts", "import x from './util'\nimport y from '../web/util.js'\nimport z from 'react'\n"),
                ("web/util.ts", ""),
                ("notes.txt", "import main"),
            ],
        );
        let g = import_graph(&list, &[], &AtomicBool::new(false));
        assert_eq!(
            pairs(&g),
            [
                "app/models.py -> app/services/pay.py",
                "app/services/__init__.py -> app/services/pay.py",
                "app/services/pay.py -> app/models.py",
                "app/services/pay.py -> main.py ?",
                "back end/core/a.py -> back end/core/b.py",
                "main.py -> app/__init__.py",
                "main.py -> app/models.py",
                "main.py -> app/services/pay.py",
                "web/ш.ts -> web/util.ts",
            ]
        );
        let top = g.folder_level("");
        assert_eq!(top.nodes.iter().map(|n| (n.path.as_str(), n.files)).collect::<Vec<_>>(), [("app", 5), ("back end", 3), ("main.py", 0), ("web", 2)]);
        assert_eq!(top.links, [(0, 2, 1, true), (2, 0, 3, false)]);
        assert_eq!(g.folder_level("app").nodes.len(), 4);
        assert_eq!(g.files_level("app").nodes.len(), 5);
        assert_eq!((g.descend("back end").as_str(), g.descend("").as_str(), g.count("web")), ("back end/core", "", 2));
        assert_eq!(g.descend("nowhere"), "nowhere");
        // A source folder of the project comes first.
        let g = import_graph(&list, &["back end/core".into()], &AtomicBool::new(false));
        assert!(pairs(&g).contains(&"back end/core/a.py -> back end/core/types.py".to_string()));
        assert!(import_graph(&list, &[], &AtomicBool::new(true)).imports.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cycles_are_found() {
        assert_eq!(cycles(6, &[(0, 1), (1, 2), (2, 0), (2, 3), (3, 4), (5, 5)]), [Some(0), Some(0), Some(0), None, None, None]);
        let two = cycles(5, &[(0, 1), (1, 0), (1, 2), (3, 4), (4, 3)]);
        assert!(two[0] == two[1] && two[3] == two[4] && two[0] != two[3] && two[2].is_none());
        assert!(cycles(0, &[]).is_empty());
        // Deep, and no recursion.
        let n = 200_000;
        let ring: Vec<(usize, usize)> = (0..n).map(|i| (i, (i + 1) % n)).collect();
        assert!(cycles(n, &ring).iter().all(Option::is_some));
    }
}
