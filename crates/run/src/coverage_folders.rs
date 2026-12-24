//! A coverage report by folders: every folder and file with its numbers, what the run touched
//! least first. Python files of the project that the run never loaded are shown too, apart
//! from the numbers: coverage.py does not know them, so they have no lines to count.

use crate::coverage::Report;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// The last part of the path.
    pub name: String,
    pub path: PathBuf,
    /// Relative to the project, with `/`.
    pub rel: String,
    pub depth: usize,
    pub folder: bool,
    pub covered: usize,
    pub statements: usize,
    /// Files the run did not load: 1 for such a file, their number for a folder.
    pub unloaded: usize,
    /// The first line that did not run, 0-based.
    pub first_missed: Option<usize>,
}

impl Node {
    /// `None`: nothing in it was measured.
    pub fn percent(&self) -> Option<f64> {
        (self.statements > 0).then(|| self.covered as f64 * 100.0 / self.statements as f64)
    }

    /// Smaller comes first: not loaded, then the lowest share of lines.
    fn rank(&self) -> (f64, usize) {
        // A file with nothing to run (`__init__.py`) needs no tests.
        let p = self.percent().unwrap_or(if self.unloaded > 0 { -1.0 } else { 101.0 });
        (p, usize::MAX - (self.statements - self.covered.min(self.statements)))
    }
}

/// The Python files of the project the run did not load. Empty ones have nothing to test.
/// Reads the sizes from the disk: not for the UI thread.
pub fn unloaded(root: &Path, files: &[String], report: &Report) -> Vec<String> {
    let same = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    let loaded: HashSet<String> = report.files.iter().map(|f| same(&f.path)).collect();
    let python = files.iter().filter(|f| f.ends_with(".py"));
    python.filter(|f| !loaded.contains(&same(&root.join(f)))).filter(|f| std::fs::metadata(root.join(f)).is_ok_and(|m| m.len() > 0)).cloned().collect()
}

/// All folders and files, parents before their children, each folder's children by how little
/// of them ran.
pub fn tree(root: &Path, report: &Report, unloaded: &[String]) -> Vec<Node> {
    let mut leaves: BTreeMap<String, Node> = BTreeMap::new();
    for f in &report.files {
        let rel = f.path.strip_prefix(root).unwrap_or(&f.path).to_string_lossy().replace('\\', "/");
        let n = Node { path: f.path.clone(), covered: f.covered.len(), statements: f.statements, first_missed: f.missed.iter().min().copied(), ..Default::default() };
        leaves.insert(rel, n);
    }
    for rel in unloaded {
        leaves.entry(rel.clone()).or_insert_with(|| Node { path: root.join(rel), unloaded: 1, ..Default::default() });
    }
    let mut folders: BTreeMap<String, Node> = BTreeMap::new();
    for (rel, n) in &leaves {
        for (i, _) in rel.match_indices('/') {
            let dir = &rel[..i];
            let f = folders.entry(dir.to_string()).or_insert_with(|| Node { path: root.join(dir), folder: true, ..Default::default() });
            f.covered += n.covered;
            f.statements += n.statements;
            f.unloaded += n.unloaded;
        }
    }
    let mut children: BTreeMap<String, Vec<Node>> = BTreeMap::new();
    for (rel, mut n) in leaves.into_iter().chain(folders) {
        let (parent, name) = rel.rsplit_once('/').unwrap_or(("", &rel));
        (n.name, n.depth) = (name.to_string(), rel.matches('/').count());
        let parent = parent.to_string();
        n.rel = rel;
        children.entry(parent).or_default().push(n);
    }
    for c in children.values_mut() {
        c.sort_by(|a, b| {
            let (x, y) = (a.rank(), b.rank());
            x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then_with(|| a.name.cmp(&b.name))
        });
    }
    let mut out = Vec::new();
    let mut stack: Vec<Node> = children.remove("").unwrap_or_default().into_iter().rev().collect();
    while let Some(n) = stack.pop() {
        if n.folder {
            stack.extend(children.remove(&n.rel).unwrap_or_default().into_iter().rev());
        }
        out.push(n);
    }
    out
}

/// The nodes shown when the folders `closed` are closed.
pub fn shown(nodes: &[Node], closed: &HashSet<String>) -> Vec<usize> {
    let mut out = Vec::new();
    let mut hidden = usize::MAX;
    for (i, n) in nodes.iter().enumerate() {
        if n.depth > hidden {
            continue;
        }
        hidden = if n.folder && closed.contains(&n.rel) { n.depth } else { usize::MAX };
        out.push(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coverage::FileCoverage;

    fn file(path: PathBuf, covered: usize, missed: usize) -> FileCoverage {
        FileCoverage { path, covered: (0..covered).collect(), missed: (covered..covered + missed).collect(), statements: covered + missed, percent: 0.0 }
    }

    #[test]
    fn folders_add_up_and_the_least_covered_come_first() {
        let root = Path::new("proj");
        let report = Report {
            files: vec![file(root.join("app/a.py"), 9, 1), file(root.join("app/db/b.py"), 1, 9), file(root.join("main.py"), 4, 0), file(root.join("app/__init__.py"), 0, 0)],
            percent: 0.0,
        };
        let t = tree(root, &report, &["tools/мій x.py".into(), "app/db/c.py".into()]);
        let shown_all: Vec<String> = t.iter().map(|n| format!("{}{} {}/{} {}", " ".repeat(n.depth), n.name, n.covered, n.statements, n.unloaded)).collect();
        assert_eq!(
            shown_all,
            ["tools 0/0 1", " мій x.py 0/0 1", "app 10/20 1", " db 1/10 1", "  c.py 0/0 1", "  b.py 1/10 0", " a.py 9/10 0", " __init__.py 0/0 0", "main.py 4/4 0"]
        );
        assert_eq!((t[2].percent(), t[0].percent(), t[5].first_missed), (Some(50.0), None, Some(1)));
        let closed = HashSet::from(["app/db".to_string(), "tools".into()]);
        assert_eq!(shown(&t, &closed).iter().map(|i| t[*i].name.as_str()).collect::<Vec<_>>(), ["tools", "app", "db", "a.py", "__init__.py", "main.py"]);
        assert!(tree(root, &Report::default(), &[]).is_empty());
    }

    #[test]
    fn files_the_run_did_not_load() {
        let root = std::env::temp_dir().join(format!("litebrisk-cov-{}", std::process::id()));
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        for (f, text) in [("pkg/__init__.py", ""), ("pkg/a.py", "x = 1\n"), ("b.py", "y = 1\n"), ("c.txt", "z")] {
            std::fs::write(root.join(f), text).unwrap();
        }
        let files: Vec<String> = ["pkg/__init__.py", "pkg/a.py", "b.py", "c.txt", "gone.py"].map(String::from).to_vec();
        let report = Report { files: vec![file(root.join("b.py"), 1, 0)], percent: 100.0 };
        assert_eq!(unloaded(&root, &files, &report), ["pkg/a.py"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
