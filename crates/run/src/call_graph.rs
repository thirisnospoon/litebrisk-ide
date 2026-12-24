//! Who called whom in a profiled run, for a diagram: the project's own functions, or also those
//! of libraries right around them. A project function that only a library calls (a callback, a
//! request handler) says by whom instead of a line that would have to guess the way.

use crate::profile::{Profile, Row};
use crate::traceback::in_project;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// More functions than this are not a picture: those with the most time are drawn.
pub const MAX: usize = 150;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Its place in the profile's rows.
    pub row: usize,
    pub own: bool,
    /// Libraries' functions that call it, when they are not drawn.
    pub called_by: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    /// (from, to, calls): places in `nodes`.
    pub links: Vec<(usize, usize, u64)>,
    /// All functions there are to draw; more than `nodes` when it is cut.
    pub all: usize,
}

pub fn build(p: &Profile, root: &Path, libraries: bool) -> Graph {
    let own: Vec<bool> = p.rows.iter().map(|r| r.file != "~" && in_project(root, &r.file)).collect();
    let mut shown: HashSet<usize> = (0..own.len()).filter(|&i| own[i]).collect();
    if libraries {
        let near = p.calls.iter().filter(|c| own[c.0] || own[c.1]).flat_map(|c| [c.0, c.1]);
        // A built-in such as `len` tells nothing, unless it calls the project's code (`sorted`).
        let calls_own: HashSet<usize> = p.calls.iter().filter(|c| own[c.1]).map(|c| c.0).collect();
        shown.extend(near.filter(|&i| p.rows[i].file != "~" || calls_own.contains(&i)));
    }
    let mut order: Vec<usize> = shown.into_iter().collect();
    order.sort_by(|&a, &b| p.rows[b].total.total_cmp(&p.rows[a].total).then(a.cmp(&b)));
    let all = order.len();
    order.truncate(MAX);
    let at: HashMap<usize, usize> = order.iter().enumerate().map(|(i, &row)| (row, i)).collect();
    let mut callers: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut links = Vec::new();
    for &(from, to, calls) in &p.calls {
        let Some(&to_node) = at.get(&to) else { continue };
        match at.get(&from) {
            Some(&from_node) => links.push((from_node, to_node, calls)),
            None if own[to] && !own[from] => callers.entry(to_node).or_default().push(short_name(&p.rows[from])),
            None => {}
        }
    }
    links.sort_unstable();
    let nodes = order.iter().enumerate().map(|(i, &row)| {
        let mut called_by = callers.remove(&i).unwrap_or_default();
        called_by.sort();
        called_by.dedup();
        Node { row, own: own[row], called_by }
    });
    Graph { nodes: nodes.collect(), links, all }
}

/// `sorted` for `<built-in method builtins.sorted>`, `run (events.py)` for a library's function.
pub fn short_name(r: &Row) -> String {
    if r.file == "~" {
        let name = r.func.trim_start_matches('<').trim_end_matches('>');
        let name = name.strip_prefix("built-in method ").unwrap_or(name);
        return name.strip_prefix("builtins.").unwrap_or(name).to_string();
    }
    let file = r.file.rsplit(['/', '\\']).next().unwrap_or_default();
    if r.func == "<module>" { file.to_string() } else { format!("{} ({file})", r.func) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        let row = |file: &str, func: &str, total: f64| Row { file: file.into(), line: 1, func: func.into(), calls: 1, primitive: 1, own: 0., total };
        Profile {
            rows: vec![
                row("/p/app.py", "<module>", 9.),
                row("/p/app.py", "main", 8.),
                row("~", "<built-in method builtins.sorted>", 3.),
                row("/p/app.py", "key", 2.),
                row("/lib/json/__init__.py", "loads", 1.),
                row("/lib/json/decoder.py", "decode", 0.9),
                row("~", "<built-in method builtins.len>", 0.1),
                row("/p/.venv/Lib/site-packages/x.py", "y", 0.05),
            ],
            total: 9.,
            calls: vec![(0, 1, 1), (1, 2, 1), (2, 3, 40), (1, 4, 2), (4, 5, 2), (1, 6, 7), (3, 3, 5)],
        }
    }

    fn drawn(p: &Profile, libraries: bool) -> (Vec<String>, Vec<(String, String, u64)>) {
        let g = build(p, Path::new("/p"), libraries);
        let name = |i: usize| short_name(&p.rows[g.nodes[i].row]);
        ((0..g.nodes.len()).map(name).collect(), g.links.iter().map(|l| (name(l.0), name(l.1), l.2)).collect())
    }

    #[test]
    fn own_code_alone_and_with_libraries() {
        let p = profile();
        let t = |s: &str| s.to_string();
        let (nodes, links) = drawn(&p, false);
        assert_eq!(nodes, ["app.py", "main (app.py)", "key (app.py)"]);
        assert_eq!(links, [(t("app.py"), t("main (app.py)"), 1), (t("key (app.py)"), t("key (app.py)"), 5)]);
        assert_eq!(build(&p, Path::new("/p"), false).nodes[2].called_by, ["sorted"]);
        let (nodes, links) = drawn(&p, true);
        // Not `decode`, a library's own matter, nor `len`.
        assert_eq!(nodes, ["app.py", "main (app.py)", "sorted", "key (app.py)", "loads (__init__.py)"]);
        assert!(links.contains(&(t("sorted"), t("key (app.py)"), 40)), "{links:?}");
        assert!(build(&p, Path::new("/p"), true).nodes[3].called_by.is_empty());
    }

    #[test]
    fn a_big_run_is_cut_and_an_empty_one_is_empty() {
        let mut p = profile();
        let row = p.rows[1].clone();
        p.rows.extend((0..500).map(|i| Row { func: format!("f{i}"), total: i as f64, ..row.clone() }));
        let g = build(&p, Path::new("/p"), false);
        assert_eq!((g.nodes.len(), g.all), (MAX, 503));
        assert_eq!(p.rows[g.nodes[0].row].func, "f499");
        assert_eq!(build(&Profile::default(), Path::new("/p"), true), Graph::default());
    }
}
