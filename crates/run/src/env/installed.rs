//! What an interpreter has installed, read from its site-packages folder (no Python started),
//! the requirement lines of a requirements file, and the distribution an import comes from.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::packages::normalize;

/// The interpreter's site-packages folders: a virtual or conda environment's, or a Windows
/// install's `Lib\site-packages`. Empty when they can't be told without starting Python.
pub fn site_packages(python: &Path) -> Vec<PathBuf> {
    let base = crate::Interpreter::venv_dir_of(python)
        .or_else(|| super::conda::prefix(python).map(Path::to_path_buf))
        .or_else(|| python.parent().filter(|d| d.join("Lib").join("site-packages").is_dir()).map(Path::to_path_buf));
    let Some(base) = base else { return Vec::new() };
    let win = base.join("Lib").join("site-packages");
    if win.is_dir() {
        return vec![win];
    }
    let Ok(lib) = std::fs::read_dir(base.join("lib")) else { return Vec::new() };
    lib.flatten().map(|d| d.path().join("site-packages")).filter(|p| p.is_dir()).collect()
}

/// An installed distribution: its version and its `*.dist-info` (`*.egg-info`) folder.
#[derive(Clone, Debug)]
pub struct Dist {
    pub version: String,
    info: PathBuf,
}

impl Dist {
    /// Installed from a folder, a file or Git, not from a package index (PEP 610).
    pub fn is_direct(&self) -> bool {
        self.info.join("direct_url.json").is_file()
    }

    /// The name as published, from the metadata's headers.
    pub fn name(&self) -> Option<String> {
        self.header("Name:").next()
    }

    /// What installed it ("pip", "uv", "conda"), if it says.
    pub fn installer(&self) -> Option<String> {
        std::fs::read_to_string(self.info.join("INSTALLER")).ok().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty())
    }

    /// The normalized names of the distributions it needs, those of its extras included.
    pub fn requires(&self) -> Vec<String> {
        let end = |s: &str| s.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).unwrap_or(s.len());
        self.header("Requires-Dist:").map(|r| normalize(&r[..end(&r)])).collect()
    }

    /// The groups of `entry_points.txt` ("console_scripts", "pytest11").
    pub fn entry_point_groups(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.info.join("entry_points.txt")).unwrap_or_default();
        text.lines().filter_map(|l| Some(l.trim().strip_prefix('[')?.strip_suffix(']')?.trim().to_string())).collect()
    }

    /// The names it is imported by: its outermost packages and modules, dotted for a part of
    /// a namespace package (`google.cloud.storage`).
    pub fn modules(&self) -> Vec<String> {
        let files = std::fs::read_to_string(self.info.join("RECORD")).unwrap_or_default();
        let found = modules_of(files.lines().map(|l| l.split(',').next().unwrap_or(l)));
        if !found.is_empty() {
            return found;
        }
        let top = std::fs::read_to_string(self.info.join("top_level.txt")).unwrap_or_default();
        top.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.replace('/', ".")).collect()
    }

    /// The text of its metadata.
    pub(super) fn metadata(&self) -> String {
        let read = std::fs::read(self.info.join("METADATA")).or_else(|_| std::fs::read(self.info.join("PKG-INFO")));
        read.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }

    /// The files it put into site-packages: as recorded (`/`), and where they are. What it
    /// put elsewhere (scripts) is left out.
    pub(super) fn files(&self) -> Vec<(String, PathBuf)> {
        let Some(site) = self.info.parent() else { return Vec::new() };
        let record = std::fs::read_to_string(self.info.join("RECORD")).unwrap_or_default();
        record
            .lines()
            .map(|l| l.split(',').next().unwrap_or(l).trim_matches('"').replace('\\', "/"))
            .filter(|f| !f.is_empty() && !f.starts_with('/') && !f.contains(':') && !f.split('/').any(|p| p == ".."))
            .map(|f| {
                let path = site.join(&f);
                (f, path)
            })
            .collect()
    }

    /// The values of the metadata header `key`; the description after the headers is not read.
    fn header(&self, key: &'static str) -> impl Iterator<Item = String> {
        let file = std::fs::File::open(self.info.join("METADATA")).or_else(|_| std::fs::File::open(self.info.join("PKG-INFO")));
        let lines = file.ok().map(|f| std::io::BufRead::lines(std::io::BufReader::new(f)));
        lines
            .into_iter()
            .flatten()
            .map_while(Result::ok)
            .take_while(|l| !l.trim().is_empty())
            .filter_map(move |l| l.strip_prefix(key).map(|v| v.trim().to_string()))
    }
}

/// The outermost packages and top-level modules among the installed `files`.
fn modules_of<'a>(files: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut packages: Vec<String> = Vec::new();
    let mut modules: Vec<String> = Vec::new();
    for f in files {
        let f = f.trim_matches('"').replace('\\', "/");
        let (dir, name) = f.rsplit_once('/').unwrap_or(("", &f));
        let stem = name.split('.').next().unwrap_or(name);
        let code = [".py", ".pyd", ".so"].iter().any(|e| name.ends_with(e));
        if !code || dir.split('/').any(|p| p == ".." || p.contains(['.', '-'])) || stem.is_empty() || stem.contains('-') {
            continue;
        }
        if stem == "__init__" && !dir.is_empty() {
            packages.push(dir.replace('/', "."));
        } else if dir.is_empty() {
            modules.push(stem.to_string());
        }
    }
    packages.sort();
    // Sorted, a package comes before what is inside it.
    let mut out: Vec<String> = Vec::new();
    for p in packages {
        if !out.iter().any(|o| p == *o || p.strip_prefix(o.as_str()).is_some_and(|r| r.starts_with('.'))) {
            out.push(p);
        }
    }
    modules.retain(|m| !out.contains(m));
    out.extend(modules);
    out.dedup();
    out
}

/// The installed distributions by normalized name, or `None` when the site-packages folder
/// is not known.
pub fn dists(python: &Path) -> Option<HashMap<String, Dist>> {
    let dirs = site_packages(python);
    if dirs.is_empty() {
        return None;
    }
    let mut out = HashMap::new();
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(stem) = n.strip_suffix(".dist-info").or_else(|| n.strip_suffix(".egg-info")) {
                // `Name-1.2.3` (the version never has a `-`).
                let (name, version) = stem.rsplit_once('-').unwrap_or((stem, ""));
                out.insert(normalize(name), Dist { version: version.to_string(), info: e.path() });
            }
        }
    }
    Some(out)
}

/// The normalized names of the installed distributions, or `None` when the site-packages
/// folder is not known.
pub fn installed(python: &Path) -> Option<HashSet<String>> {
    dists(python).map(|d| d.into_keys().collect())
}

/// A requirement of a requirements file: the project name and where it is (bytes of the
/// whole text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    pub name: String,
    pub range: Range<usize>,
    /// The whole requirement, as pip takes it (`requests[socks]>=2`).
    pub spec: String,
}

/// The requirements of a requirements file: options (`-r`, `-e`, `--index-url`), URLs, paths
/// and comments are skipped; markers are kept in the spec.
pub fn requirements(text: &str) -> Vec<Requirement> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let body = line.split(" #").next().unwrap_or("").trim_end();
        let lead = body.len() - body.trim_start().len();
        let body = body.trim_start();
        if body.is_empty() || body.starts_with(['#', '-', '.', '/']) || body.contains("://") || body.contains(" @ ") {
            continue;
        }
        let end = body.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).unwrap_or(body.len());
        if end == 0 {
            continue;
        }
        let a = start + lead;
        out.push(Requirement { name: body[..end].to_string(), range: a..a + end, spec: body.to_string() });
    }
    out
}

/// Whether a file is a requirements file (`requirements.txt`, `requirements-dev.txt`, …).
pub fn is_requirements_file(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        let n = n.to_ascii_lowercase();
        n.ends_with(".txt") && (n.starts_with("requirements") || n.contains("-requirements") || n.starts_with("constraints"))
    })
}

/// Imports whose distribution has another name.
const DISTS: &[(&str, &str)] = &[
    ("PIL", "Pillow"),
    ("cv2", "opencv-python"),
    ("sklearn", "scikit-learn"),
    ("skimage", "scikit-image"),
    ("yaml", "PyYAML"),
    ("bs4", "beautifulsoup4"),
    ("dateutil", "python-dateutil"),
    ("dotenv", "python-dotenv"),
    ("jwt", "PyJWT"),
    ("magic", "python-magic"),
    ("serial", "pyserial"),
    ("usb", "pyusb"),
    ("Crypto", "pycryptodome"),
    ("OpenSSL", "pyOpenSSL"),
    ("git", "GitPython"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("fitz", "PyMuPDF"),
    ("google.protobuf", "protobuf"),
    ("attr", "attrs"),
    ("win32api", "pywin32"),
    ("win32con", "pywin32"),
    ("win32com", "pywin32"),
    ("MySQLdb", "mysqlclient"),
    ("psycopg2", "psycopg2-binary"),
    ("zmq", "pyzmq"),
    ("telegram", "python-telegram-bot"),
    ("discord", "discord.py"),
    ("socks", "PySocks"),
    ("Levenshtein", "python-Levenshtein"),
    ("slugify", "python-slugify"),
    ("multipart", "python-multipart"),
    ("jose", "python-jose"),
    ("ldap", "python-ldap"),
    ("tensorflow_hub", "tensorflow-hub"),
    ("sentencepiece", "sentencepiece"),
    ("kafka", "kafka-python"),
    ("pkg_resources", "setuptools"),
    ("websocket", "websocket-client"),
    // Left the standard library in Python 3.12; setuptools brings its own copy.
    ("distutils", "setuptools"),
];

/// The distribution to install for an unresolved import (`cv2.data` → `opencv-python`).
pub fn dist_for_module(module: &str) -> String {
    let m = module.trim_start_matches('.');
    if let Some((_, d)) = DISTS.iter().find(|(k, _)| m == *k || m.strip_prefix(*k).is_some_and(|r| r.starts_with('.'))) {
        return d.to_string();
    }
    m.split('.').next().unwrap_or(m).replace('_', "-")
}

/// The modules an uninstalled distribution is most likely imported by.
pub fn modules_for_dist(dist: &str) -> Vec<String> {
    let name = normalize(dist);
    let known: Vec<String> = DISTS.iter().filter(|(_, d)| normalize(d) == name).map(|(m, _)| m.to_string()).collect();
    if known.is_empty() {
        vec![name.replace('-', "_")]
    } else {
        known
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_lines() {
        let t = "# deps\nrequests[socks]>=2  # http\n-r dev.txt\n  numpy==1.26 ; python_version > '3'\ngit+https://x/y.git\n./local\nFlask_Login\n";
        let r = requirements(t);
        assert_eq!(r.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["requests", "numpy", "Flask_Login"]);
        assert_eq!(&t[r[1].range.clone()], "numpy");
        assert_eq!(r[0].spec, "requests[socks]>=2");
        assert!(is_requirements_file(Path::new("requirements-dev.txt")));
        assert!(!is_requirements_file(Path::new("notes.txt")));
    }

    #[test]
    fn import_names() {
        assert_eq!(dist_for_module("cv2"), "opencv-python");
        assert_eq!(dist_for_module("google.protobuf.message"), "protobuf");
        assert_eq!(dist_for_module("requests.adapters"), "requests");
        assert_eq!(dist_for_module("typing_extensions"), "typing-extensions");
        assert_eq!(dist_for_module("PILLOW"), "PILLOW");
    }

    #[test]
    fn modules_of_a_distribution() {
        let of = |files: &[&str]| modules_of(files.iter().copied());
        assert_eq!(of(&["PIL/__init__.py", "PIL/Image.py", "PIL/sub/__init__.py", "pillow-1.dist-info/METADATA", "../../Scripts/x.py"]), ["PIL"]);
        assert_eq!(of(&["six.py", "__pycache__/six.cpython-312.pyc"]), ["six"]);
        assert_eq!(of(&["_yaml/__init__.py", "yaml/__init__.py", "yaml/_yaml.cp312-win_amd64.pyd"]), ["_yaml", "yaml"]);
        assert_eq!(of(&["google/cloud/storage/__init__.py", "google/cloud/storage/blob/__init__.py"]), ["google.cloud.storage"]);
        assert_eq!(of(&["fast.cpython-312-x86_64-linux-gnu.so"]), ["fast"]);
        assert!(of(&["x.pth", "x-1.data/scripts/run.py"]).is_empty());
        assert_eq!(modules_for_dist("Pillow"), ["PIL"]);
        assert_eq!(modules_for_dist("typing-extensions"), ["typing_extensions"]);
    }

    #[test]
    fn reads_dist_info() {
        let d = std::env::temp_dir().join(format!("litebrisk-site-{}", std::process::id()));
        let site = d.join("Lib").join("site-packages");
        std::fs::create_dir_all(site.join("Flask_Login-0.6.3.dist-info")).unwrap();
        std::fs::create_dir_all(site.join("six-1.16.0.egg-info")).unwrap();
        std::fs::write(site.join("Flask_Login-0.6.3.dist-info").join("direct_url.json"), "{}").unwrap();
        std::fs::write(d.join("pyvenv.cfg"), "home = x\n").unwrap();
        std::fs::create_dir_all(d.join("Scripts")).unwrap();
        let py = d.join("Scripts").join("python.exe");
        std::fs::write(&py, "").unwrap();
        let got = installed(&py);
        let direct = dists(&py).map(|d| (d["flask-login"].is_direct(), d["six"].is_direct(), d["six"].version.clone()));
        let _ = std::fs::remove_dir_all(&d);
        let got = got.expect("site-packages");
        assert!(got.contains("flask-login") && got.contains("six"), "{got:?}");
        assert_eq!(direct, Some((true, false, "1.16.0".to_string())));
    }
}
