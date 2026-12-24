//! Python files that import each other in a circle: the import lines that make it, and the one
//! that is the cheapest to put off, into the functions that need it or under `TYPE_CHECKING`.

use crate::facts::{Facts, Import, Kind, MODULE};
use crate::imports::{is_shared, lazy, statement, without};
use crate::project::Project;
use crate::rewrite::{apply, future_annotations, rewritten, typing_imports, Edit};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

/// How an import can wait. In the order of their cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Move {
    /// Only annotations use it.
    Typing,
    /// Only functions use it.
    Functions,
}

/// The imports of one file by another that run when the file is imported.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// By their paths in the project.
    pub from: String,
    pub to: String,
    /// The first of its lines, 0-based, and all of them as one text each.
    pub lines: Vec<(usize, String)>,
    /// The names to move.
    pub bound: Vec<String>,
    /// How they can be moved, when all can.
    pub how: Option<Move>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cycle {
    /// Every file that imports itself through the others.
    pub files: Vec<String>,
    pub steps: Vec<Step>,
    /// One shortest circle, in the order of its imports: indexes into `steps`.
    pub round: Vec<usize>,
    /// The step to move, and whether no circle is left without it.
    pub best: Option<(usize, bool)>,
}

/// Steps of one cycle that are tried: each reads and parses a file.
const MAX_TRIED: usize = 200;

/// Whether the statement runs when the file is imported.
fn runs(facts: &Facts, im: &Import) -> bool {
    let mut at = im.owner;
    while at != MODULE {
        let Some(d) = facts.defs.get(at as usize) else { return false };
        if matches!(d.kind, Kind::Function | Kind::Method | Kind::Main) {
            return false;
        }
        at = d.parent;
    }
    !im.typing
}

/// The cycles of the project, the smallest first. `texts`: a file's text by its path.
pub fn find(p: &Project, texts: impl Fn(&str) -> Option<String>, cancel: &AtomicBool) -> Vec<Cycle> {
    let mut edges: BTreeMap<(usize, usize), Vec<&Import>> = BTreeMap::new();
    for (i, f) in p.files.iter().enumerate() {
        for im in f.facts.imports.iter().filter(|im| runs(&f.facts, im)) {
            if let Some((to, _)) = p.target(i, im).filter(|t| t.0 != i) {
                edges.entry((i, to)).or_default().push(im);
            }
        }
    }
    let pairs: Vec<(usize, usize)> = edges.keys().copied().collect();
    let in_cycle = index::import_graph::cycles(p.files.len(), &pairs);
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, c) in in_cycle.iter().enumerate() {
        if let Some(c) = c {
            groups.entry(*c).or_default().push(i);
        }
    }
    let mut out: Vec<Cycle> = Vec::new();
    for files in groups.into_values() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let at: HashMap<usize, usize> = files.iter().enumerate().map(|(i, f)| (*f, i)).collect();
        let inside: Vec<(usize, usize)> = pairs.iter().filter(|(a, b)| at.contains_key(a) && at.contains_key(b)).copied().collect();
        let local: Vec<(usize, usize)> = inside.iter().map(|(a, b)| (at[a], at[b])).collect();
        let mut steps: Vec<Step> = inside.iter().map(|e| step(p, *e, &edges[e], &texts)).collect();
        // What is left of the circle without a step decides, then how cheap the step is.
        let mut order: Vec<(usize, usize)> = (0..steps.len())
            .take_while(|_| !cancel.load(Ordering::Relaxed))
            .map(|i| {
                let rest: Vec<(usize, usize)> = local.iter().enumerate().filter(|(j, _)| *j != i).map(|e| *e.1).collect();
                (index::import_graph::cycles(files.len(), &rest).iter().flatten().count(), i)
            })
            .collect();
        order.sort_unstable();
        let mut best: Option<((usize, Move, usize), usize)> = None;
        for &(left, i) in order.iter().take(MAX_TRIED) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let moved = movable(p, inside[i].0, &steps[i].bound).then(|| texts(&steps[i].from)).flatten().and_then(|t| postpone(&t, &steps[i].bound, &|m| p.module(inside[i].0, m).is_some()));
            let Some((_, how)) = moved else { continue };
            steps[i].how = Some(how);
            let cost = (left, how, steps[i].bound.len());
            if best.is_none_or(|(b, _)| cost < b) {
                best = Some((cost, i));
            }
        }
        out.push(Cycle { round: round(files.len(), &local), files: files.iter().map(|f| p.files[*f].rel.clone()).collect(), steps, best: best.map(|((left, ..), i)| (i, left == 0)) });
    }
    out.sort_by(|a, b| (a.files.len(), &a.files).cmp(&(b.files.len(), &b.files)));
    out
}

fn step(p: &Project, (from, to): (usize, usize), imports: &[&Import], texts: &impl Fn(&str) -> Option<String>) -> Step {
    let rel = p.files[from].rel.clone();
    let text = texts(&rel).unwrap_or_default();
    let mut seen = HashSet::new();
    let lines = imports.iter().filter(|i| seen.insert(i.range.clone())).map(|i| {
        let stated: Vec<&str> = text.get(i.range.clone()).unwrap_or("").split_whitespace().collect();
        (text.get(..i.range.start).map_or(i.line, |t| t.matches('\n').count()), stated.join(" "))
    });
    Step { lines: lines.collect(), bound: imports.iter().map(|i| i.bound.clone()).collect(), from: rel, to: p.files[to].rel.clone(), how: None }
}

/// Whether nobody else counts on the names being in the module `file`.
fn movable(p: &Project, file: usize, bound: &[String]) -> bool {
    let f = &p.files[file];
    let at_top = |b: &String| f.facts.imports.iter().filter(|i| i.bound == *b).all(|i| i.owner == MODULE && !i.guarded && *b != "*" && !is_shared(p, file, i));
    !f.rel.ends_with("__init__.py") && bound.iter().all(at_top)
}

/// The shortest circle, as indexes into `edges`.
fn round(nodes: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut from: Vec<Vec<usize>> = vec![Vec::new(); nodes];
    for (i, e) in edges.iter().enumerate() {
        from[e.0].push(i);
    }
    let mut best: Vec<usize> = Vec::new();
    // A circle of two is the shortest there is; of a huge knot any short one will do.
    for start in (0..nodes).take(500) {
        let mut by: Vec<Option<usize>> = vec![None; nodes];
        let mut queue = VecDeque::from([start]);
        'search: while let Some(n) = queue.pop_front() {
            for &e in &from[n] {
                let to = edges[e].1;
                if to == start {
                    let mut path = vec![e];
                    let mut at = n;
                    while let Some(e) = by[at].filter(|_| at != start) {
                        path.push(e);
                        at = edges[e].0;
                    }
                    path.reverse();
                    if best.is_empty() || path.len() < best.len() {
                        best = path;
                    }
                    break 'search;
                }
                if by[to].is_none() {
                    by[to] = Some(e);
                    queue.push_back(to);
                }
            }
        }
        if best.len() == 2 {
            break;
        }
    }
    best
}

/// `text` with the module-level imports of `bound` put off, and the dearest way it took. None
/// when one of them is needed while the file is imported. `project`: whether a top module is
/// the project's.
pub fn postpone(text: &str, bound: &[String], project: &dyn Fn(&str) -> bool) -> Option<(String, Move)> {
    let mut how = Move::Typing;
    let new = rewritten(text, |text| {
        let mut text = text.to_string();
        for b in bound {
            text = match for_typing(&text, b, project) {
                Some(t) => t,
                None => {
                    how = Move::Functions;
                    let line = Facts::read(&text)?.imports.iter().find(|i| i.bound == *b && i.owner == MODULE)?.line;
                    let edits = lazy(&text, line, b)?;
                    apply(&text, edits)
                }
            };
        }
        Some(text)
    })?;
    Some((new, how))
}

/// Decorators that do not look at the annotations of what they decorate.
pub(crate) fn is_plain_decorator(name: &str) -> bool {
    const PLAIN: [&str; 17] = [
        "property", "staticmethod", "classmethod", "abstractmethod", "cached_property", "cache", "lru_cache", "wraps", "contextmanager", "asynccontextmanager", "override", "final",
        "overload", "setter", "getter", "deleter", "total_ordering",
    ];
    PLAIN.contains(&name.rsplit('.').next().unwrap_or(name))
}

/// Moves the import of `bound` under `if TYPE_CHECKING:` when only the annotations of functions
/// and variables use it, and puts quotes around those.
fn for_typing(text: &str, bound: &str, project: &dyn Fn(&str) -> bool) -> Option<String> {
    let tree = syntax::parse_full(syntax::Lang::Python, text, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    let facts = Facts::of(&tree, text);
    let mut of_name = facts.imports.iter().filter(|i| i.bound == bound);
    let im = of_name.next().filter(|i| i.owner == MODULE && !i.guarded)?;
    if of_name.next().is_some() {
        return None;
    }
    let bare = future_annotations(text);
    let mut quoted: BTreeMap<usize, Edit> = BTreeMap::new();
    let mut c = tree.walk();
    'walk: loop {
        let n = c.node();
        if n.kind() == "identifier" && text.get(n.byte_range()) == Some(bound) && !im.range.contains(&n.start_byte()) {
            let field = c.field_name();
            let parent = n.parent()?;
            let member = parent.kind() == "attribute" && field == Some("attribute") || parent.kind() == "keyword_argument" && field == Some("name");
            if !member {
                let r = annotation(n, text)?;
                let own = text.get(r.clone())?;
                if !bare {
                    if own.contains(['"', '\'', '\n']) {
                        return None;
                    }
                    quoted.insert(r.start, (r.clone(), format!("\"{own}\"")));
                }
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
    // Used nowhere: imported for what it does, or for others.
    let used = facts.id(bound).is_some_and(|id| facts.uses.iter().any(|u| u.name == id && !u.attr));
    if !used && quoted.is_empty() {
        return None;
    }
    let mut edits: Vec<Edit> = quoted.into_values().collect();
    edits.push(without(text, &facts, im)?);
    typing_imports(&apply(text, edits), &[statement(im)], project)
}

/// The whole annotation around `n`, when Python and libraries can do without its value.
fn annotation(n: tree_sitter::Node, text: &str) -> Option<std::ops::Range<usize>> {
    let mut found = None;
    let mut at = n;
    while let Some(p) = at.parent() {
        match p.kind() {
            "type" => found = Some(p.byte_range()),
            // A dataclass or a model reads the types of its fields.
            "class_definition" if found.is_some() => return found,
            "assignment" if found.is_some() => {
                let mut up = p;
                while let Some(q) = up.parent() {
                    match q.kind() {
                        "class_definition" => return None,
                        "function_definition" => return found,
                        _ => up = q,
                    }
                }
                return found;
            }
            "function_definition" if found.is_some() => {
                let decorated = p.parent().filter(|d| d.kind() == "decorated_definition");
                let read = decorated.is_some_and(|d| {
                    let mut c = d.walk();
                    let any = d.children(&mut c).filter(|k| k.kind() == "decorator").any(|k| {
                        let name = text.get(k.byte_range()).unwrap_or("").trim_start_matches('@');
                        !is_plain_decorator(name.split('(').next().unwrap_or("").trim())
                    });
                    any
                });
                return found.filter(|_| !read);
            }
            _ => {}
        }
        at = p;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::File;

    fn cycles_of(files: &[(&str, &str)]) -> Vec<Cycle> {
        let p = Project::new(files.iter().map(|(r, t)| File { rel: r.to_string(), facts: Facts::read(t).unwrap() }).collect(), &[]);
        let text = |rel: &str| files.iter().find(|f| f.0 == rel).map(|f| f.1.to_string());
        find(&p, text, &AtomicBool::new(false))
    }

    #[test]
    fn a_circle_and_its_cheapest_import() {
        let c = cycles_of(&[
            ("app/a.py", "import os\nfrom app.b import (\n    go,\n    Base,\n)\n\nclass A(Base):\n    pass\n\ndef run():\n    go()\n"),
            ("app/b.py", "from app.c import C\n\nclass Base: pass\n\ndef go(): return C()\n"),
            ("app/c.py", "from app import a\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from app.b import go\n\nclass C: pass\n\ndef f(x: a.A) -> None: pass\n"),
            ("app/main.py", "from app.a import A\n"),
        ]);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].files, ["app/a.py", "app/b.py", "app/c.py"]);
        let lines: Vec<_> = c[0].steps.iter().map(|s| (s.lines[0].clone(), s.how)).collect();
        assert_eq!(
            lines,
            [
                ((1, "from app.b import ( go, Base, )".to_string()), None),
                ((0, "from app.c import C".to_string()), None),
                ((0, "from app import a".to_string()), Some(Move::Typing)),
            ]
        );
        assert_eq!((c[0].round.clone(), c[0].best), (vec![0, 1, 2], Some((2, true))));
    }

    #[test]
    fn imports_that_wait_make_no_circle() {
        assert!(cycles_of(&[("a.py", "import b\n"), ("b.py", "def f():\n    import a\n")]).is_empty());
        assert!(cycles_of(&[("a.py", "import b\n"), ("b.py", "if __name__ == '__main__':\n    import a\n")]).is_empty());
        assert_eq!(cycles_of(&[("a.py", "import b\n"), ("b.py", "if x:\n    pass\nelse:\n    import a\n")]).len(), 1);
        assert_eq!(cycles_of(&[("a.py", "import b\n"), ("b.py", "class K:\n    import a\n")]).len(), 1);
    }

    #[test]
    fn a_knot_is_untied_as_far_as_it_goes() {
        // Two circles through b: moving b's use of a leaves the other.
        let c = cycles_of(&[
            ("a.py", "import b\nx = b.y\n"),
            ("b.py", "import a\nimport c\ndef f():\n    a.go()\nz = c.z\n"),
            ("c.py", "import b\nx = b.y\n"),
        ]);
        let best = c[0].best.unwrap();
        assert_eq!((c[0].steps[best.0].from.as_str(), c[0].steps[best.0].to.as_str(), best.1), ("b.py", "a.py", false));
        // Nothing can be moved: both need the other while they are imported.
        assert_eq!(cycles_of(&[("a.py", "import b\nx = b.y\n"), ("b.py", "import a\ny = a.x\n")])[0].best, None);
    }

    fn moved(text: &str, bound: &[&str]) -> Option<(String, Move)> {
        let b: Vec<String> = bound.iter().map(|b| b.to_string()).collect();
        postpone(text, &b, &|m| m == "app")
    }

    #[test]
    fn an_import_for_annotations_goes_under_type_checking() {
        let t = "import os\nfrom app.b import B, C\n\n\ndef f(x: B, y: list[B] = 1) -> B | None:\n    z: B = x\n    return C\n";
        let want = "import os\nfrom app.b import C\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from app.b import B\n\n\ndef f(x: \"B\", y: \"list[B]\" = 1) -> \"B | None\":\n    z: \"B\" = x\n    return C\n";
        let (new, how) = moved(t, &["B"]).unwrap();
        // Where the import of `typing` stands is the import block's business.
        assert_eq!(new.lines().collect::<HashSet<_>>(), want.lines().collect::<HashSet<_>>());
        assert_eq!(how, Move::Typing);
        assert!(moved(&format!("from __future__ import annotations\n{t}"), &["B"]).unwrap().0.contains("def f(x: B, y: list[B] = 1) -> B | None:"));
    }

    #[test]
    fn an_import_for_functions_goes_into_them() {
        let (new, how) = moved("from app.b import B, C\r\n\r\ndef f(x: B):\r\n    return C(x)\r\n", &["B", "C"]).unwrap();
        assert_eq!(how, Move::Functions);
        assert!(new.contains("def f(x: \"B\"):\r\n    from app.b import C\r\n    return C(x)\r\n") && new.contains("    from app.b import B\r\n"), "{new}");
    }

    #[test]
    fn what_is_read_when_the_file_runs_stays() {
        for t in [
            "from app.b import B\nx = B()\n",
            "from app.b import B\nclass K(B): pass\n",
            "from app.b import B\nclass K:\n    f: B\n",
            "from app.b import B\n@app.get('/')\ndef f(x: B): pass\n",
            "from app.b import B\n",
            "try:\n    from app.b import B\nexcept ImportError:\n    B = 1\ndef f(x: B): pass\n",
        ] {
            assert_eq!(moved(t, &["B"]), None, "{t}");
        }
        assert!(moved("from app.b import B\nclass K:\n    @property\n    def f(self) -> B: pass\n", &["B"]).is_some());
    }
}
