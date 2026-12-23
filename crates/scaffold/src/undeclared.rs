//! The imports of one file that no requirement of the project covers, for the editor. It says
//! only what is sure: the package is installed, so what imports it is known, and the project
//! lists its packages in files that are read here and nowhere else.

use crate::requirements::{family, own_name, sole_target, uses, Missing};
use run::env::declared;
use run::env::installed::{self, Dist};
use run::env::packages::normalize;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use syntax::Tree;

/// Files that list packages in ways that are not read here.
const OTHER: &[&str] = &["setup.py", "setup.cfg", "Pipfile", "environment.yml", "environment.yaml", "conda.yaml", "requirements.in"];

/// The packages a project declares and has installed.
pub struct Dependencies {
    root: PathBuf,
    /// The folders the project's own modules are in.
    sources: Vec<PathBuf>,
    /// Families of the declared ones.
    known: HashSet<String>,
    dists: HashMap<String, Dist>,
    /// The first part of a module, and the packages with modules in it.
    modules: HashMap<String, Vec<(String, String)>>,
    main: PathBuf,
    tests: Option<PathBuf>,
}

/// Changes when something is installed or a declaring file is written.
pub type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

pub fn stamp(root: &Path, python: &Path) -> Stamp {
    let other = OTHER.iter().map(|f| root.join(f));
    let all = declared::files(root).into_iter().chain(other).chain(installed::site_packages(python));
    all.map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).ok(), p)).map(|(t, p)| (p, t)).collect()
}

impl Dependencies {
    /// `None` when the project declares nothing, or not only in files that are read here.
    pub fn read(root: &Path, sources: &[PathBuf], python: &Path) -> Option<Dependencies> {
        if OTHER.iter().any(|f| root.join(f).is_file()) {
            return None;
        }
        let files = declared::files(root);
        let mut entries = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).ok()?;
            entries.extend(declared::declared(f, &text).into_iter().map(|d| (f.clone(), d)));
        }
        let mut known: HashSet<String> = entries.iter().map(|(_, d)| family(&d.name)).collect();
        if known.is_empty() {
            return None;
        }
        known.extend(own_name(root));
        let dists = installed::dists(python)?;
        let mut modules: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (name, d) in &dists {
            for m in d.modules() {
                let top = m.split('.').next().unwrap_or(&m).to_string();
                modules.entry(top).or_default().push((m, name.clone()));
            }
        }
        let (main, tests) = sole_target(&files, &entries);
        Some(Dependencies { root: root.to_path_buf(), sources: sources.to_vec(), known, dists, modules, main: main?, tests })
    }

    /// The package `module` (dotted) comes from, when it is installed and not declared.
    fn missing(&self, module: &str, tests: bool) -> Option<Missing> {
        let top = module.split('.').next().unwrap_or(module);
        let mut from: Vec<&String> = self.modules.get(top)?.iter().filter(|(m, _)| crate::requirements::covers(m, module)).map(|(_, d)| d).collect();
        from.sort();
        // Any of several builds declared is enough. One installed from a folder is worked on.
        let declared = |n: &&String| self.known.contains(&family(n)) || self.dists[*n].is_direct();
        if from.is_empty() || from.iter().any(declared) || self.known.contains(&family(&installed::dist_for_module(module))) {
            return None;
        }
        Some(Missing { module: top.to_string(), ..self.as_missing(from[0], &self.dists[from[0]], tests) })
    }

    fn as_missing(&self, key: &str, dist: &Dist, tests: bool) -> Missing {
        let name = dist.name().unwrap_or_else(|| key.to_string());
        let target = self.tests.as_ref().filter(|_| tests).unwrap_or(&self.main).clone();
        Missing { name, version: Some(dist.version.clone()).filter(|v| !v.is_empty()), module: String::new(), at: Default::default(), files: 1, target }
    }

    /// Every installed package as something to declare.
    pub fn installed(&self, tests: bool) -> impl Iterator<Item = Missing> + '_ {
        self.dists.iter().map(move |(key, dist)| self.as_missing(key, dist, tests))
    }

    /// Imports in `file` of packages that are not declared: the module's place, and the package.
    pub fn check(&self, file: &Path, tests: bool, tree: &Tree, text: &str, is_stdlib: fn(&str) -> bool) -> Vec<(Range<usize>, Missing)> {
        // A part of the project with requirements of its own.
        let inner = file.ancestors().skip(1).take_while(|d| *d != self.root);
        if !file.starts_with(&self.root) || inner.into_iter().any(|d| d.join("pyproject.toml").is_file() || d.join("requirements.txt").is_file() || d.join("setup.py").is_file()) {
            return Vec::new();
        }
        let here = file.parent().map(Path::to_path_buf);
        let own = |top: &str| {
            let is = |d: &PathBuf| d.join(top).is_dir() || d.join(format!("{top}.py")).is_file();
            is(&self.root) || is(&self.root.join("src")) || self.sources.iter().any(is) || here.as_ref().is_some_and(is)
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (module, at) in uses(tree, text) {
            let top = module.split('.').next().unwrap_or(&module);
            if is_stdlib(top) || top.starts_with('_') || own(top) {
                continue;
            }
            if let Some(m) = self.missing(&module, tests).filter(|m| seen.insert(normalize(&m.name))) {
                out.push((at, m));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_sure() {
        let root = std::env::temp_dir().join(format!("litebrisk-undeclared-{} ї", std::process::id()));
        let site = root.join(".venv/Lib/site-packages");
        let write = |p: PathBuf, t: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        let dist = |name: &str, version: &str, files: &str| {
            let info = site.join(format!("{name}-{version}.dist-info"));
            write(info.join("RECORD"), files);
            write(info.join("METADATA"), &format!("Name: {name}\n\n"));
            info
        };
        write(root.join(".venv/pyvenv.cfg"), "home = x\n");
        dist("requests", "2.0", "requests/__init__.py,,\n");
        dist("urllib3", "2.1", "urllib3/__init__.py,,\n");
        dist("PyYAML", "6.0", "yaml/__init__.py,,\n");
        dist("google_cloud_storage", "3.0", "google/cloud/storage/__init__.py,,\n");
        write(dist("mine", "0.1", "mine/__init__.py,,\n").join("direct_url.json"), "{}");
        dist("helpers", "1.0", "helpers/__init__.py,,\n");
        write(root.join("helpers.py"), "");
        write(root.join("requirements.txt"), "requests>=2\n");
        write(root.join("requirements-dev.txt"), "pytest\n");
        let python = root.join(".venv/Scripts/python.exe");
        let text = "import os\nimport requests\nimport yaml, urllib3.util\nfrom google.cloud import storage\nimport unknown, mine, helpers\nimport yaml\ntry:\n    import urllib3\nexcept ImportError: ...\n";
        let tree = syntax::parse_full(syntax::Lang::Python, text, None).unwrap();
        let found = |file: &str, tests: bool| -> Vec<(String, String, String)> {
            let Some(d) = Dependencies::read(&root, &[], &python) else { return Vec::new() };
            let all = d.check(&root.join(file), tests, &tree, text, |m| m == "os");
            all.into_iter().map(|(r, m)| (text[r].to_string(), m.name, m.target.file_name().unwrap().to_string_lossy().into_owned())).collect()
        };
        let row = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        let main = "requirements.txt";
        assert_eq!(found("a.py", false), [row("yaml", "PyYAML", main), row("urllib3.util", "urllib3", main), row("google.cloud", "google_cloud_storage", main)]);
        assert_eq!(found("tests/test_a.py", true)[0], row("yaml", "PyYAML", "requirements-dev.txt"));
        // A part with its own list, a file outside the project.
        write(root.join("tool/requirements.txt"), "");
        assert!(found("tool/a.py", false).is_empty() && found(&root.with_file_name("b.py").to_string_lossy(), false).is_empty());
        // Declared elsewhere as well: nothing is sure.
        let before = stamp(&root, &python);
        write(root.join("setup.py"), "");
        assert!(found("a.py", false).is_empty());
        assert_ne!(before, stamp(&root, &python));
        std::fs::remove_file(root.join("setup.py")).unwrap();
        // Nothing declared.
        write(root.join(main), "# none\n");
        write(root.join("requirements-dev.txt"), "");
        assert!(found("a.py", false).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
