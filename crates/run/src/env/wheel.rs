//! The files of one version of a package, to read what an update changes: of the installed
//! version from its folder, of a newer one from the package index. What is downloaded is
//! opened as an archive and read; nothing of it is unpacked, imported or run.

use super::installed::Dist;
use super::logged::{self, Failure, Log};
use super::version::Version;
use super::versions::public_index;
use i18n::tr;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// A larger source file is data.
const MAX_FILE: u64 = 4 << 20;
/// Of a changelog shown.
const MAX_CHANGELOG: usize = 40_000;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Contents {
    /// `.py` and `.pyi` files by path.
    pub files: BTreeMap<String, String>,
    pub binaries: Vec<String>,
    /// The headers of METADATA.
    pub metadata: String,
    /// The changelog in the archive, if it has one.
    #[serde(default)]
    pub changelog: String,
}

/// Reads the archive of a version from the Simple API: `index name version output`.
const FETCH: &str = r##"
import hashlib, html.parser, io, json, re, sys, tarfile, urllib.parse, urllib.request, zipfile

index, name, version, out = sys.argv[1:5]
MAX_ARCHIVE, MAX_FILE, MAX_ALL = 300 << 20, 4 << 20, 200 << 20
norm = lambda n: re.sub(r"[-_.]+", "-", n).lower()

def get(url, limit):
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.pypi.simple.v1+json, text/html;q=0.1", "User-Agent": "litebrisk"})
    with urllib.request.urlopen(req, timeout=30) as r:
        data = r.read(limit + 1)
    if len(data) > limit:
        sys.exit("The package is larger than %d MB" % (limit >> 20))
    return data

class Links(html.parser.HTMLParser):
    def __init__(self):
        super().__init__()
        self.files = []
    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "a" and a.get("href"):
            url, _, mark = a["href"].partition("#")
            kind, _, value = mark.partition("=")
            self.files.append({"filename": urllib.parse.unquote(url.rsplit("/", 1)[-1]), "url": url, "hashes": {kind: value} if value else {}})

page = urllib.parse.urljoin(index, name + "/")
if page.startswith("file:"):
    page += "index.json"
try:
    data = get(page, 64 << 20)
    if data.lstrip()[:1] == b"{":
        files = json.loads(data)["files"]
    else:
        links = Links()
        links.feed(data.decode("utf-8", "replace"))
        files = links.files
except OSError as e:
    sys.exit("The package index does not answer: %s" % e)

def rank(f):
    n = f["filename"]
    if n.endswith(".whl"):
        parts = n.split("-")
        if len(parts) < 5 or parts[1] != version:
            return None
        here = "win" if sys.platform == "win32" else "macos" if sys.platform == "darwin" else "linux"
        return 0 if n.endswith("-any.whl") else 1 if here in parts[-1] and "cp%d%d" % sys.version_info[:2] in n else 2 if here in parts[-1] else 3
    for end in (".tar.gz", ".zip", ".tar.bz2", ".tar.xz"):
        if n.endswith(end):
            stem = n[:-len(end)]
            head, _, tail = stem.rpartition("-")
            if tail == version and norm(head) == norm(name):
                return 4
    return None

ranked = sorted(((rank(f), i) for i, f in enumerate(files) if rank(f) is not None))
if not ranked:
    sys.exit("The package index has no file of %s %s" % (name, version))
best = files[ranked[0][1]]
print("Reading " + best["filename"], flush=True)
try:
    data = get(urllib.parse.urljoin(page, best["url"]), MAX_ARCHIVE)
except OSError as e:
    sys.exit("The download failed: %s" % e)
want = (best.get("hashes") or {}).get("sha256")
if want and hashlib.sha256(data).hexdigest() != want:
    sys.exit("%s is not what the package index says it is: its checksum differs" % best["filename"])

wheel = best["filename"].endswith(".whl")
def entries():
    if best["filename"].endswith((".whl", ".zip")):
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            for i in z.infolist():
                if not i.is_dir():
                    yield i.filename, i.file_size, lambda: z.open(i)
    else:
        with tarfile.open(fileobj=io.BytesIO(data)) as t:
            for i in t:
                if i.isfile():
                    yield i.name, i.size, lambda: t.extractfile(i)

found = {"files": {}, "binaries": [], "metadata": "", "changelog": ""}
total = 0
for path, size, open_it in entries():
    if not wheel:
        path = path.partition("/")[2]
        if path.startswith("src/"):
            path = path[4:]
    last = path.rsplit("/", 1)[-1]
    log = re.match(r"(?i)(changelog|changes|history|news|release[-_ ]?notes)(\.(md|rst|txt))?$", last)
    code = path.endswith((".py", ".pyi"))
    meta = last == "PKG-INFO" and "/" not in path or last == "METADATA" and path.count("/") == 1 and ".dist-info/" in path
    if path.endswith((".pyd", ".so")):
        found["binaries"].append(path)
    if not (code or log or meta) or size > MAX_FILE:
        continue
    total += size
    if total > MAX_ALL:
        sys.exit("The package has more than %d MB of code" % (MAX_ALL >> 20))
    with open_it() as f:
        text = f.read(MAX_FILE).decode("utf-8", "replace")
    if code:
        found["files"][path] = text
    elif meta:
        found["metadata"] = text
    elif len(text) > len(found["changelog"]):
        found["changelog"] = text
with open(out, "w", encoding="utf-8") as f:
    json.dump(found, f)
"##;

/// What the index has as `version` of `name`. Blocks: for the background.
pub fn fetch(python: &Path, root: &Path, name: &str, version: &str, log: &Log, cancel: &AtomicBool) -> Result<Contents, Failure> {
    let Some(index) = public_index(python, root) else {
        return Err(Failure::Failed(tr("The project uses another package index: Litebrisk IDE does not ask it").into()));
    };
    fetch_from(python, &index, name, version, log, cancel)
}

fn fetch_from(python: &Path, index: &str, name: &str, version: &str, log: &Log, cancel: &AtomicBool) -> Result<Contents, Failure> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out = std::env::temp_dir().join(format!("litebrisk-package-{}-{n}.json", std::process::id()));
    let mut c = super::pip_command(python);
    // -I: nothing of the project's folder is imported.
    c.args(["-I", "-c", FETCH, index, name, version]).arg(&out);
    let ran = logged::run(c, log, cancel);
    let read = std::fs::read(&out);
    let _ = std::fs::remove_file(&out);
    ran?;
    let read = read.map_err(|e| Failure::Failed(e.to_string()))?;
    serde_json::from_slice(&read).map_err(|e| Failure::Failed(e.to_string()))
}

/// The files of an installed package.
pub fn installed(dist: &Dist) -> Contents {
    let mut out = Contents { metadata: dist.metadata(), ..Default::default() };
    for (rel, path) in dist.files() {
        if rel.ends_with(".pyd") || rel.ends_with(".so") {
            out.binaries.push(rel);
        } else if (rel.ends_with(".py") || rel.ends_with(".pyi")) && std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_FILE) {
            if let Ok(b) = std::fs::read(&path) {
                out.files.insert(rel, String::from_utf8_lossy(&b).into_owned());
            }
        }
    }
    out
}

impl Contents {
    fn header<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.metadata.lines().take_while(|l| !l.trim().is_empty()).filter_map(move |l| l.strip_prefix(key)?.strip_prefix(':').map(str::trim))
    }

    pub fn requires_python(&self) -> Option<&str> {
        self.header("Requires-Python").next()
    }

    /// The packages it needs, those of its extras left out.
    pub fn requires(&self) -> Vec<&str> {
        self.header("Requires-Dist").filter(|r| !r.contains("extra ==") && !r.contains("extra==")).collect()
    }

    /// The address of the changelog, if the package names one.
    pub fn changelog_url(&self) -> Option<&str> {
        self.header("Project-URL").find_map(|u| {
            let (label, url) = u.split_once(',')?;
            let label = label.to_lowercase();
            let url = url.trim();
            (["change", "release", "history", "news"].iter().any(|w| label.contains(w)) && (url.starts_with("https://") || url.starts_with("http://"))).then_some(url)
        })
    }

    /// What the changelog says about the versions after `old`, up to `new`.
    pub fn changes(&self, old: &str, new: &str) -> Option<String> {
        // Some packages end their description with it.
        let description = self.metadata.split_once("\n\n").map_or("", |(_, d)| d);
        section(&self.changelog, old, new).or_else(|| section(&description.replace('\r', ""), old, new))
    }
}

/// The version a heading of a changelog is about.
fn heading(line: &str, next: Option<&str>) -> Option<Version> {
    let l = line.trim();
    if l.is_empty() || l.chars().count() > 100 || line.starts_with([' ', '\t']) {
        return None;
    }
    let marked = l.starts_with('#');
    let ruled = next.map(str::trim).is_some_and(|n| n.len() >= 3 && ["=", "-", "~", "^", "+", "*"].iter().any(|c| n.replace(c, "").is_empty()));
    let words = l.trim_start_matches(['#', ' ', '*']).split([' ', ',', '(', ')', '[', ']', ':', '*', '/']).filter(|w| !w.is_empty());
    let mut found = words.enumerate().filter_map(|(i, w)| {
        let w = w.trim_start_matches(['v', 'V']);
        let version = w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.');
        version.then(|| Version::parse(w)).flatten().map(|v| (i, v))
    });
    let (at, v) = found.next()?;
    // Plain text is a heading when it starts with the version: `1.2.3 (2024-01-01)`.
    (marked || ruled || (at == 0 && l.split_whitespace().count() <= 4 && !l.starts_with(['-', '*', '+']))).then_some(v)
}

fn section(text: &str, old: &str, new: &str) -> Option<String> {
    let (old, new) = (Version::parse(old)?, Version::parse(new)?);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    let mut inside = false;
    for (i, l) in lines.iter().enumerate() {
        if let Some(v) = heading(l, lines.get(i + 1).copied()) {
            inside = v > old && v <= new;
        }
        if inside {
            if out.len() + l.len() > MAX_CHANGELOG {
                out.push('…');
                break;
            }
            out.push_str(l);
            out.push('\n');
        }
    }
    Some(out.trim_end().to_string()).filter(|o| !o.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_versions_between() {
        let md = "# Changelog\n\n## [Unreleased]\n- later\n\n## [2.1.0] - 2024\n- c\n\n## v2.0\n- b\n### Fixed in 2.0\n- x\n\n## 1.9\n- a\n";
        assert_eq!(section(md, "1.9", "2.1").unwrap(), "## [2.1.0] - 2024\n- c\n\n## v2.0\n- b\n### Fixed in 2.0\n- x");
        assert_eq!(section(md, "2.0", "2.1").unwrap(), "## [2.1.0] - 2024\n- c");
        assert_eq!(section(md, "2.1", "2.2"), None);
        let rst = "Version 3.1\n-----------\n\n- needs 1.0.0 of x\n\n3.0 (2020)\n==========\n\n- é\n";
        assert_eq!(section(rst, "3.0", "3.1").unwrap(), "Version 3.1\n-----------\n\n- needs 1.0.0 of x");
        assert_eq!(section("1.2.3 (2024-01-01)\n- a\n1.2.2\n- b\n", "1.2.2", "1.2.3").unwrap(), "1.2.3 (2024-01-01)\n- a");
        for bad in ["", "no versions here\n", "- 1.2.3 is good\n"] {
            assert_eq!(section(bad, "1.0", "2.0"), None);
        }
    }

    #[test]
    fn headers() {
        let c = Contents {
            metadata: "Name: x\nRequires-Python: >=3.9\nRequires-Dist: a>=1\nRequires-Dist: b; extra == 'x'\nProject-URL: Changelog, https://e.org/c\n\nRequires-Dist: no\n".into(),
            ..Default::default()
        };
        assert_eq!((c.requires_python(), c.requires(), c.changelog_url()), (Some(">=3.9"), vec!["a>=1"], Some("https://e.org/c")));
        assert_eq!(Contents::default().changelog_url(), None);
    }

    /// The script against a folder that looks like an index, when a Python is there.
    #[test]
    fn archives_of_a_local_index() {
        let python = Path::new("python");
        if !super::super::pip_command(python).args(["-I", "-c", "print(1)"]).output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("litebrisk wheel é {}", std::process::id()));
        std::fs::create_dir_all(dir.join("some-pkg")).unwrap();
        let make = r#"
import hashlib, io, json, sys, tarfile, zipfile
d = sys.argv[1] + "/some-pkg/"
with zipfile.ZipFile(d + "some_pkg-2.0-py3-none-any.whl", "w") as z:
    z.writestr("some_pkg/__init__.py", "x = 'é'\n")
    z.writestr("some_pkg/_c.cp312-win_amd64.pyd", b"MZ")
    z.writestr("some_pkg-2.0.dist-info/METADATA", "Name: some-pkg\n\n")
with tarfile.open(d + "some-pkg-1.0.tar.gz", "w:gz") as t:
    for n, b in [("some-pkg-1.0/src/some_pkg/__init__.py", b"y = 1\n"), ("some-pkg-1.0/CHANGES.rst", b"1.0\n---\n"), ("some-pkg-1.0/PKG-INFO", b"Name: some-pkg\n")]:
        i = tarfile.TarInfo(n); i.size = len(b); t.addfile(i, io.BytesIO(b))
good = hashlib.sha256(open(d + "some_pkg-2.0-py3-none-any.whl", "rb").read()).hexdigest()
open(d + "some_pkg-3.0-py3-none-any.whl", "wb").write(b"not a zip")
f = lambda n, h: {"filename": n, "url": n, "hashes": {"sha256": h} if h else {}}
json.dump({"files": [f("some-pkg-2.0.tar.gz", ""), f("some_pkg-2.0-py3-none-any.whl", good), f("some-pkg-1.0.tar.gz", ""), f("some_pkg-3.0-py3-none-any.whl", "0" * 64)]}, open(d + "index.json", "w"))
"#;
        assert!(super::super::pip_command(python).args(["-c", make]).arg(&dir).output().unwrap().status.success());
        let index = format!("file:///{}/simple.json", dir.to_string_lossy().replace('\\', "/").trim_start_matches('/').replace(' ', "%20"));
        let get = |v: &str| fetch_from(python, &index, "some-pkg", v, &Log::default(), &AtomicBool::new(false));
        let two = get("2.0").unwrap();
        assert_eq!((two.files["some_pkg/__init__.py"].as_str(), two.binaries.len(), two.metadata.as_str()), ("x = 'é'\n", 1, "Name: some-pkg\n\n"));
        let one = get("1.0").unwrap();
        assert_eq!((one.files.keys().map(String::as_str).collect::<Vec<_>>(), one.changelog.as_str()), (vec!["some_pkg/__init__.py"], "1.0\n---\n"));
        assert!(matches!(get("3.0"), Err(Failure::Failed(e)) if e.contains("checksum")));
        assert!(matches!(get("9.9"), Err(Failure::Failed(e)) if e.contains("no file")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
