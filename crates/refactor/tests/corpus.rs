//! Rename and Change Signature over a folder of real Python code taken as one project: every
//! file still parses, and no reference to the old name, and no call that fits the old
//! parameters only, is left. Nothing is written.
//!
//! Ignored by default (it needs a corpus and takes minutes):
//!
//! ```text
//! LITEBRISK_IDE_CORPUS=C:\Python314\Lib cargo test --release -p refactor --test corpus -- --ignored --nocapture
//! ```
//!
//! `LITEBRISK_IDE_CORPUS_LIMIT` is the number of definitions to take (200), spread over the
//! files.

use futures::executor::block_on;
use refactor::{changes, edits, Change, Finder, FuncId, Project, Target, Thing, Use};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use syntax::signature::{call_at, definition_at, parse_signature, rewrite_args, ParamKind};
use syntax::Node;

fn files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for p in entries.flatten().map(|e| e.path()) {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if !matches!(name, "__pycache__" | "site-packages") {
                files(root, &p, out);
            }
        } else if name.ends_with(".py") {
            out.extend(p.strip_prefix(root).ok().map(|r| r.to_string_lossy().replace('\\', "/")));
        }
    }
}

fn nodes(root: Node) -> Vec<Node> {
    let (mut out, mut stack) = (Vec::new(), vec![root]);
    while let Some(n) = stack.pop() {
        out.push(n);
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    out
}

struct Corpus {
    root: PathBuf,
    files: Vec<String>,
    /// The files that have a word, in the place of the editor's index.
    words: Arc<HashMap<String, HashSet<String>>>,
}

impl Corpus {
    fn new(root: PathBuf) -> Corpus {
        let mut list = Vec::new();
        files(&root, &root, &mut list);
        list.sort();
        let mut words: HashMap<String, HashSet<String>> = HashMap::new();
        for f in &list {
            let text = std::fs::read(root.join(f)).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            let own: HashSet<&str> = text.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).collect();
            for w in own {
                words.entry(w.to_string()).or_default().insert(f.clone());
            }
        }
        Corpus { root, files: list, words: Arc::new(words) }
    }

    fn project(&self, changes: &[Change]) -> Project {
        let open = changes.iter().map(|c| (c.path.clone(), c.after.clone())).collect();
        let words = self.words.clone();
        let known = move |w: &str| w.chars().all(|c| c.is_alphanumeric() || c == '_').then(|| words.get(w).cloned().unwrap_or_default());
        Project::new(&self.root, &self.files, &[], open, Some(Box::new(known)), Arc::default())
    }

    /// Module-level functions and classes, and methods: file, byte of the name.
    fn definitions(&self, p: &Project, limit: usize) -> Vec<(usize, usize)> {
        let mut all = Vec::new();
        for f in 0..p.len() {
            let Some(m) = p.module(f).filter(|m| !m.tree.root_node().has_error()) else { continue };
            for n in nodes(m.tree.root_node()).into_iter().filter(|n| matches!(n.kind(), "function_definition" | "class_definition")) {
                let (mut cur, mut depth) = (n, 0);
                while let Some(up) = cur.parent() {
                    depth += (up.kind() == "function_definition") as usize;
                    cur = up;
                }
                all.extend(n.child_by_field_name("name").filter(|_| depth == 0).map(|n| (f, n.start_byte())));
            }
        }
        let step = (all.len() / limit.max(1)).max(1);
        all.into_iter().step_by(step).collect()
    }
}

/// What still names `name` of the module `f` in the changed project, found without the
/// uses that were changed: by the imports and the types of `self`.
fn left_over(p: &Project, f: usize, name: &str, class: Option<refactor::ClassId>) -> Vec<String> {
    let stem = p.module_of(f).to_string();
    p.scan(&[name], |m| {
        let mut out = Vec::new();
        for n in nodes(m.tree.root_node()).into_iter().filter(|n| n.kind() == "identifier" && m.src(*n) == name) {
            let object = n.parent().filter(|a| a.kind() == "attribute" && a.child_by_field_name("attribute") == Some(n)).and_then(|a| a.child_by_field_name("object"));
            let bad = match (class, object) {
                (Some(c), Some(o)) => m.src(o) == "self" && m.class_around(n) == Some(c) && p.provider(c, name).is_none(),
                (Some(_), None) => false,
                (None, Some(o)) => p.eval(m, o).contains(&Thing::Module(stem.clone())),
                (None, None) => {
                    let mut up = n.parent();
                    while up.is_some_and(|u| !u.kind().ends_with("_statement")) {
                        up = up.and_then(|u| u.parent());
                    }
                    let from = up.filter(|u| u.kind() == "import_from_statement").and_then(|u| u.child_by_field_name("module_name"));
                    from.is_some_and(|x| {
                        let text: String = m.src(x).split_whitespace().collect();
                        let module = text.trim_start_matches('.');
                        x.end_byte() < n.start_byte() && p.resolve(m.file, text.len() - module.len(), module).as_deref() == Some(&stem)
                    })
                }
            };
            if bad {
                out.push(format!("{}:{}", p.rel(m.file), m.pos(n.start_byte()).line + 1));
            }
        }
        out
    })
}

#[test]
#[ignore = "needs a corpus"]
fn corpus() {
    let root = PathBuf::from(std::env::var_os("LITEBRISK_IDE_CORPUS").expect("LITEBRISK_IDE_CORPUS"));
    let limit = std::env::var("LITEBRISK_IDE_CORPUS_LIMIT").ok().and_then(|l| l.parse().ok()).unwrap_or(200);
    let c = Corpus::new(root);
    let p = c.project(&[]);
    let t = Instant::now();
    let all = c.definitions(&p, limit);
    println!("{} files read in {:.1?}, {} definitions", p.len(), t.elapsed(), all.len());
    let (mut failures, mut renamed, mut changed, mut calls, mut left) = (Vec::new(), 0, 0, 0, 0);
    let mut slowest = (Duration::ZERO, String::new());
    let (mut took, mut runs) = (Duration::ZERO, 0);
    for (i, (f, at)) in all.into_iter().enumerate() {
        if i % 50 == 49 {
            println!("{} definitions, {:.0?}", i + 1, t.elapsed());
        }
        let finder = Finder { project: &p, types: None };
        let m = p.module(f).unwrap();
        let place = format!("{}:{}", p.rel(f), m.pos(at).line + 1);
        let Some(target) = block_on(finder.target(f, at)) else { continue };
        let old = target.name().to_string();
        if old.starts_with("__") || matches!(target, Target::Library(_)) {
            continue;
        }
        let time = |t: Instant, what: &str, slowest: &mut (Duration, String)| {
            if t.elapsed() > Duration::from_secs(2) {
                println!("{:.1?} {what} {place} {old}", t.elapsed());
            }
            if t.elapsed() > slowest.0 {
                *slowest = (t.elapsed(), format!("{what} {place} {old}"));
            }
            t.elapsed()
        };
        let t = Instant::now();
        let found = block_on(finder.find(&target, true));
        let sure: Vec<Use> = found.uses.into_iter().filter(|u| u.why.is_none()).collect();
        let result = changes(&p, &edits(&sure, &old, "zz_renamed"));
        took += time(t, "rename", &mut slowest);
        runs += 1;
        match result {
            Err(e) => failures.push(format!("rename {old} at {place}: {} does not parse", e.display())),
            Ok(changes) => {
                renamed += 1;
                let after = c.project(&changes);
                let class = after.module(f).and_then(|m| m.class_around(m.leaf(at)?.parent()?.parent()?));
                for l in left_over(&after, f, &old, class) {
                    // Another definition of the name in the module: it is still there.
                    if class.is_some() || after.global(f, &old).is_empty() {
                        failures.push(format!("rename {old} at {place}: left at {l}"));
                    }
                }
            }
        }
        // A new parameter in front of the first one with a default, and the ones before it the
        // other way round: every call with arguments has to change.
        let Some(d) = definition_at(&m.tree, &m.text, at).filter(|d| !d.class && d.name_range.start == at) else { continue };
        let me = d.method && d.params.first().is_some_and(|p| matches!(p.name.as_str(), "self" | "cls")) as usize == 1;
        let mut list: Vec<String> = d.params.iter().map(|p| p.text.clone()).collect();
        let slash = d.params.iter().rposition(|p| p.name == "/").map_or(0, |i| i + 1);
        let first = (me as usize).max(slash);
        let required = d.params[first.min(d.params.len())..].iter().take_while(|p| p.kind == ParamKind::Plain && !p.default).count();
        list[first..first + required].reverse();
        list.insert(first + required, "zz_new=None".into());
        let Ok(new) = parse_signature(&list.join(", ")) else { continue };
        let id = FuncId { file: f, at };
        let t = Instant::now();
        let Some((group, _)) = finder.signature_group(id, true) else { continue };
        let result = block_on(finder.change_signature(id, &group, &new, false));
        took += time(t, "signature", &mut slowest);
        runs += 1;
        match result {
            Err(e) => failures.push(format!("signature of {old} at {place}: {e}")),
            Ok(done) => {
                changed += 1;
                calls += done.calls;
                // What is said about bases outside of the project is not about calls.
                let untouched = done.left.iter().filter(|l| !l.why.contains(" base '")).count();
                left += untouched;
                // The calls in the new text fit the new list.
                let after = c.project(&done.changes);
                let shift = |c: &Change| c.path == p.path(f);
                let grown = done.changes.iter().find(|c| shift(c)).map_or(0, |c| c.after.len().abs_diff(c.before.len()));
                let Some(am) = after.module(f) else { continue };
                // Calls in front of the definition may have another length, and the list one line.
                let Some(now) = (at.saturating_sub(grown)..=at + grown).find(|&b| am.text.is_char_boundary(b) && definition_at(&am.tree, &am.text, b).is_some_and(|d| d.name == old && d.name_range.start == b && d.params.iter().any(|p| p.name == "zz_new"))) else {
                    failures.push(format!("signature of {old} at {place}: not found again"));
                    continue;
                };
                let id = FuncId { file: f, at: now };
                let finder = Finder { project: &after, types: None };
                let Some((group, _)) = finder.signature_group(id, true) else { continue };
                let mut wrong = Vec::new();
                for call in block_on(finder.calls(&group)).into_iter().filter(|c| c.why.is_none() && !c.partial) {
                    let Some(m) = after.module(call.file) else { continue };
                    let Some(k) = call_at(&m.tree, &m.text, call.range.start) else { continue };
                    let fits = group.defs.iter().any(|d| {
                        let params = after.module(d.file).map(|m| m.params(d.at)).unwrap_or_default();
                        let skip = call.bound && params.first().is_some_and(|p| p.kind == ParamKind::Plain);
                        rewrite_args(&params, &params, &k, skip).is_ok()
                    });
                    if !fits {
                        wrong.push(format!("{}:{}", after.rel(call.file), m.pos(call.range.start).line + 1));
                    }
                }
                if wrong.len() > untouched {
                    failures.push(format!("signature of {old} at {place}: {} calls do not fit ({untouched} reported): {}", wrong.len(), wrong.join(", ")));
                }
            }
        }
    }
    println!("{renamed} renames, {changed} signatures with {calls} calls ({left} places reported), {:.0?} on average, slowest {:.1?} ({})", took / runs.max(1), slowest.0, slowest.1);
    for f in &failures {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} failures", failures.len());
}
