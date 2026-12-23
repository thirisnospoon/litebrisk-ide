//! Newer versions of the dependencies in `requirements*.txt` and `pyproject.toml`: finding the
//! dependencies in the text, asking the package index about them, and what to write.
//!
//! Only names go out, and only to the index pip itself would ask. Nothing is asked for a file
//! or a project that also uses another index, a folder of packages or a private source: a name
//! may come from there and mean something.

use super::packages::{index_url, normalize, PYPI};
use super::version::{Spec, Version};
use super::{offline, pip_command};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A dependency with a version, as written.
#[derive(Clone, Debug)]
pub struct Dependency {
    /// Normalized.
    pub name: String,
    /// The specifier's bytes in the text.
    range: Range<usize>,
    spec: Spec,
    /// The byte its hint is drawn at: after the requirement, before a comment.
    at: usize,
}

impl Dependency {
    /// The change in the file's text that names `version`; `None` when it does already.
    pub(super) fn update_to(&self, version: &str) -> Option<(Range<usize>, String)> {
        let (r, text) = self.spec.update(version)?;
        Some((self.range.start + r.start..self.range.start + r.end, text))
    }
}

/// The dependencies of a file, and whether their names may be told to the package index.
#[derive(Debug, Default)]
pub struct Dependencies {
    pub list: Vec<Dependency>,
    /// The file names another source of packages.
    pub private: bool,
    /// The lowest Python the project supports (`requires-python`).
    pub python: Option<Version>,
}

pub fn has_dependencies(path: &Path) -> bool {
    super::installed::is_requirements_file(path) || path.file_name().is_some_and(|n| n == "pyproject.toml")
}

/// The dependencies in the `text` of the file `path`.
pub fn dependencies(path: &Path, text: &str) -> Dependencies {
    if super::installed::is_requirements_file(path) {
        requirements(path, text)
    } else {
        pyproject(text)
    }
}

/// `name[extras] specifier; marker` starting at byte `start` of the file, its hint at `at`.
fn requirement(body: &str, start: usize, at: usize) -> Option<Dependency> {
    let name = body.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')).count();
    if name == 0 || body.contains('@') {
        return None;
    }
    let mut from = name + body[name..].len() - body[name..].trim_start().len();
    if body[from..].starts_with('[') {
        from += body[from..].find(']')? + 1;
    }
    let to = body[from..].find(';').map_or(body.len(), |i| from + i);
    let inner = body[from..to].trim();
    let from = from + body[from..to].find(inner)?;
    let (from, inner) = match inner.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        Some(i) => (from + 1, i),
        None => (from, inner),
    };
    let spec = Spec::parse(inner, false)?;
    Some(Dependency { name: normalize(&body[..name]), range: start + from..start + from + inner.len(), spec, at })
}

fn requirements(path: &Path, text: &str) -> Dependencies {
    let list = super::installed::requirements(text)
        .into_iter()
        // A pinned hash would no longer fit the new version.
        .filter(|r| !r.spec.contains("--hash") && !r.spec.ends_with('\\'))
        .filter_map(|r| requirement(&r.spec, r.range.start, r.range.start + r.spec.len()))
        .collect();
    Dependencies { list, private: other_index(path, text, 0), python: None }
}

/// Whether a requirements file, or one it includes, says where else packages come from.
fn other_index(path: &Path, text: &str, depth: usize) -> bool {
    const OPTIONS: &[&str] = &["-i", "--index-url", "--extra-index-url", "-f", "--find-links", "--no-index"];
    text.lines().any(|l| {
        let l = l.trim();
        let (option, value) = l.split_once([' ', '=']).unwrap_or((l, ""));
        if matches!(option, "-r" | "--requirement" | "-c" | "--constraint") {
            let file = path.with_file_name(value.split(" #").next().unwrap_or(value).trim());
            // Too deep, or not readable: what it says is not known.
            return depth > 4 || std::fs::read_to_string(&file).map_or(true, |t| other_index(&file, &t, depth + 1));
        }
        OPTIONS.contains(&option) || ["-i", "-f"].iter().any(|o| l.starts_with(o))
    })
}

/// Strings of one TOML line (without their quotes), each with how many `{` it is inside of,
/// and the line without its comment.
pub(super) fn toml_strings(line: &str) -> (Vec<(Range<usize>, usize)>, &str) {
    let mut out = Vec::new();
    let (mut depth, mut open) = (0usize, None);
    for (i, c) in line.char_indices() {
        match (open, c) {
            (Some((start, q)), c) if c == q => {
                out.push((start..i, depth));
                open = None;
            }
            (Some(_), _) => {}
            (None, '"' | '\'') => open = Some((i + 1, c)),
            (None, '{') => depth += 1,
            (None, '}') => depth = depth.saturating_sub(1),
            (None, '#') => return (out, &line[..i]),
            _ => {}
        }
    }
    (out, line)
}

/// The Python versions a `pyproject.toml` allows: `[project] requires-python`, or `python` of
/// Poetry's dependencies.
pub fn requires_python(text: &str) -> Option<Spec> {
    let mut section = "";
    for raw in text.lines() {
        let (strings, line) = toml_strings(raw);
        let body = line.trim();
        if body.starts_with('[') {
            section = body.trim_matches(['[', ']']).trim();
            continue;
        }
        let key = body.split_once('=').map_or("", |(k, _)| k.trim());
        let poetry = section == "tool.poetry.dependencies" && key == "python";
        if poetry || section == "project" && key == "requires-python" {
            return strings.first().and_then(|(r, _)| Spec::parse(&line[r.clone()], poetry));
        }
    }
    None
}

/// The `[packages]` and `[dev-packages]` of a Pipfile as pip takes them, and the names of
/// those that come from Git or a folder, which are left out.
pub fn pipfile(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut specs, mut skipped) = (Vec::new(), Vec::new());
    let mut wanted = false;
    for raw in text.lines() {
        let (strings, line) = toml_strings(raw);
        let body = line.trim();
        if body.starts_with('[') {
            wanted = matches!(body, "[packages]" | "[dev-packages]");
            continue;
        }
        let Some((key, value)) = body.split_once('=').filter(|_| wanted) else { continue };
        let (name, value) = (key.trim().trim_matches(['"', '\'']), value.trim());
        if !value.starts_with('{') {
            let version = value.trim_matches(['"', '\'']);
            specs.push(if version == "*" { name.to_string() } else { format!("{name}{version}") });
            continue;
        }
        // `{version = ">=1", extras = ["x", "y"], markers = "…"}`: the key before each string.
        let mut last = "";
        let (mut version, mut markers, mut extras, mut elsewhere) = ("", "", Vec::new(), value.contains("path") && value.contains("editable"));
        for (r, _) in &strings {
            let before = line[..r.start - 1].trim_end();
            if let Some(k) = before.strip_suffix('=').or_else(|| before.strip_suffix('[').and_then(|b| b.trim_end().strip_suffix('='))) {
                last = k.trim_end().rsplit([' ', ',', '{']).next().unwrap_or_default();
            }
            let text = &line[r.clone()];
            match last {
                "version" => version = text,
                "markers" => markers = text,
                "extras" => extras.push(text),
                "git" | "path" | "file" | "ref" => elsewhere = true,
                _ => {}
            }
        }
        if elsewhere {
            skipped.push(name.to_string());
            continue;
        }
        let extras = if extras.is_empty() { String::new() } else { format!("[{}]", extras.join(",")) };
        let markers = if markers.is_empty() { String::new() } else { format!(" ; {markers}") };
        specs.push(format!("{name}{extras}{}{markers}", if version == "*" { "" } else { version }));
    }
    (specs, skipped)
}

fn pyproject(text: &str) -> Dependencies {
    let mut out = Dependencies::default();
    // Names that come from Git, a folder or a named index, and the project's own.
    let mut elsewhere: Vec<String> = Vec::new();
    let mut section = String::new();
    // The list of requirements being read goes on over lines.
    let mut in_list = false;
    let mut at = 0;
    for raw in text.split_inclusive('\n') {
        let start = at;
        at += raw.len();
        let (strings, line) = toml_strings(raw.trim_end_matches(['\n', '\r']));
        let body = line.trim();
        if !in_list && body.starts_with('[') {
            section = body.trim_matches(['[', ']']).trim().to_string();
            out.private |= matches!(section.as_str(), "tool.uv.index" | "tool.poetry.source" | "tool.pdm.source");
            if let Some(name) = section.strip_prefix("tool.uv.sources.") {
                elsewhere.push(normalize(name.trim_matches(['"', '\''])));
            }
            continue;
        }
        let (key, value) = body.split_once('=').map_or(("", ""), |(k, v)| (k.trim().trim_matches(['"', '\'']), v.trim()));
        if in_list {
        } else if section == "project" && key == "name" {
            elsewhere.extend(strings.first().map(|(r, _)| normalize(&line[r.clone()])));
        } else if section == "project" && key == "requires-python" {
            out.python = strings.first().and_then(|(r, _)| Spec::parse(&line[r.clone()], false)?.version().cloned());
        } else if section == "tool.uv.sources" && !key.is_empty() {
            elsewhere.push(normalize(key));
        } else if section.starts_with("tool.uv") && matches!(key, "index" | "index-url" | "extra-index-url" | "find-links" | "no-index") {
            out.private = true;
        } else if section.starts_with("tool.poetry") && section.ends_with("dependencies") && !key.is_empty() {
            // `name = "^1.2"` or `name = {version = "^1.2", extras = ["x"]}`.
            let version = strings.iter().find(|(r, depth)| {
                let before = line[..r.start - 1].trim_end();
                *depth == 0 && before.ends_with('=') || before.strip_suffix('=').is_some_and(|b| b.trim_end().ends_with("version"))
            });
            let own_source = ["source", "git", "path", "url", "file"].iter().any(|w| value.starts_with('{') && value.contains(&format!("{w} =")) || value.contains(&format!("{w}=")));
            let Some((r, _)) = version.filter(|_| !own_source) else { continue };
            let Some(spec) = Spec::parse(&line[r.clone()], true) else { continue };
            if key == "python" {
                out.python = spec.version().cloned();
            } else {
                out.list.push(Dependency { name: normalize(key), range: start + r.start..start + r.end, spec, at: start + line.trim_end().len() });
            }
            continue;
        } else {
            in_list = value.starts_with('[')
                && match section.as_str() {
                    "project" => key == "dependencies",
                    "project.optional-dependencies" | "dependency-groups" => true,
                    "build-system" => key == "requires",
                    "tool.uv" => key == "dev-dependencies",
                    _ => false,
                };
        }
        if !in_list {
            continue;
        }
        for (r, _) in strings.iter().filter(|(_, depth)| *depth == 0) {
            out.list.extend(requirement(&line[r.clone()], start + r.start, start + r.end + 1));
        }
        // The list's own bracket, not one of `name[extra]`.
        let after = strings.last().map_or(0, |(r, _)| r.end + 1);
        in_list = !line[after..].contains(']');
    }
    out.list.retain(|d| !elsewhere.contains(&d.name));
    out
}

/// A version on the index: its text and the Pythons it is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release(pub String, #[serde(default)] pub Option<String>);

/// What the index said about a package, and when (seconds since 1970).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Known {
    at: u64,
    releases: Vec<Release>,
}

/// The answers of one index by normalized name.
type Cache = BTreeMap<String, Known>;

/// How long an answer is used before the index is asked again.
const FRESH: Duration = Duration::from_secs(6 * 3600);
/// Answers older than this are dropped from the cache.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

/// Asks the Simple API about each name on stdin (one per line) and writes
/// `{name: [[version, requires-python], …]}`. Yanked files are left out; a package the index
/// does not have gives an empty list, one that could not be asked is missing.
const FETCH_VERSIONS: &str = r#"
import gzip, html.parser, json, re, sys, urllib.error, urllib.parse, urllib.request
from concurrent.futures import ThreadPoolExecutor

index = sys.argv[1]
norm = lambda n: re.sub(r"[-_.]+", "-", n).lower()

class Links(html.parser.HTMLParser):
    def __init__(self):
        super().__init__()
        self.files = []
    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "a" and a.get("href"):
            path = urllib.parse.urlsplit(a["href"]).path
            self.files.append({"filename": urllib.parse.unquote(path.rsplit("/", 1)[-1]), "requires-python": a.get("data-requires-python"), "yanked": "data-yanked" in a})

def version(name, file):
    if file.endswith(".whl"):
        parts = file.split("-")
        return parts[1] if len(parts) >= 5 else None
    for end in (".tar.gz", ".zip", ".tar.bz2", ".tar.xz", ".tgz"):
        if file.endswith(end):
            stem = file[:-len(end)]
            for i, c in enumerate(stem):
                if c == "-" and norm(stem[:i]) == name:
                    return stem[i + 1:]

def ask(name):
    url = urllib.parse.urljoin(index, name + "/")
    if url.startswith("file:"):
        url += "index.json"
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.pypi.simple.v1+json, text/html;q=0.1", "Accept-Encoding": "gzip", "User-Agent": "litebrisk"})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            data = r.read()
            if (r.headers.get("Content-Encoding") or "") == "gzip":
                data = gzip.decompress(data)
        if data.lstrip()[:1] == b"{":
            files = json.loads(data)["files"]
        else:
            links = Links()
            links.feed(data.decode("utf-8", "replace"))
            files = links.files
        found = {}
        for f in files:
            v = None if f.get("yanked") else version(name, f["filename"])
            if v:
                found[v] = found.get(v) or f.get("requires-python")
        return name, list(found.items())
    except urllib.error.HTTPError as e:
        return name, [] if e.code == 404 else None
    except Exception:
        return name, None

names = sys.stdin.read().split()
with ThreadPoolExecutor(8) as pool:
    print(json.dumps({n: v for n, v in pool.map(ask, names) if v is not None}))
"#;

/// The index that may be told names, or `None` when packages also come from somewhere else
/// (pip's and uv's settings, for the user or for the project).
pub(super) fn public_index(python: &Path, root: &Path) -> Option<String> {
    let own = index_url();
    if own != PYPI {
        return Some(own);
    }
    // Offline (smokes): only a local index set by the test.
    if offline() {
        return None;
    }
    const UV: &[&str] = &["UV_INDEX", "UV_INDEX_URL", "UV_DEFAULT_INDEX", "UV_EXTRA_INDEX_URL", "UV_FIND_LINKS", "UV_CONFIG_FILE"];
    let uv_folder = platform::dirs::roaming_app_data().or_else(|| platform::dirs::home().map(|h| h.join(".config")));
    let uv_files = [Some(root.join("uv.toml")), uv_folder.map(|d| d.join("uv").join("uv.toml"))];
    let uv = uv_files.iter().flatten().filter_map(|p| std::fs::read_to_string(p).ok()).any(|t| t.contains("index") || t.contains("find-links"));
    if uv || UV.iter().any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty())) {
        return None;
    }
    // Without pip (made by uv) there are no pip settings to follow.
    let out = pip_command(python).args(["-m", "pip", "config", "list"]).output().ok()?;
    let list = String::from_utf8_lossy(&out.stdout).into_owned();
    pip_index(if out.status.success() { &list } else { "" })
}

/// The one index in what `pip config list` prints (`global.index-url='https://…'`).
fn pip_index(list: &str) -> Option<String> {
    let mut index = PYPI.to_string();
    for (key, value) in list.lines().filter_map(|l| l.split_once('=')) {
        let value = value.trim().trim_matches(['\'', '"']).trim();
        match key.trim().rsplit('.').next().unwrap_or_default() {
            _ if value.is_empty() => {}
            "extra-index-url" | "find-links" | "no-index" => return None,
            // Credentials in the address: a private index.
            "index-url" if value.contains('@') || !value.starts_with("https://") => return None,
            "index-url" => index = format!("{}/", value.trim_end_matches('/')),
            _ => {}
        }
    }
    Some(index)
}

fn cache_file(index: &str) -> PathBuf {
    let h = index.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    platform::dirs::config_dir().join(format!("package-versions-{:08x}.json", h as u32))
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What the index has of `names`: from the cache, and with `ask` from the index itself for
/// those it was not asked about in the last hours. Blocks: for the background.
pub fn releases(python: &Path, root: &Path, names: &[String], ask: bool) -> HashMap<String, Vec<Release>> {
    let Some(index) = public_index(python, root) else { return HashMap::new() };
    let file = cache_file(&index);
    let mut cache: Cache = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let age = |k: &Known| Duration::from_secs(now().saturating_sub(k.at));
    // A local index is cheap to read again (and tests change theirs).
    let fresh = |k: &Known| age(k) < FRESH && !index.starts_with("file:");
    let missing: Vec<&str> = names.iter().filter(|n| !cache.get(*n).is_some_and(fresh)).map(String::as_str).collect();
    if ask && !missing.is_empty() {
        match fetch(python, &index, &missing) {
            Ok(got) => {
                cache.retain(|_, k| age(k) < KEEP);
                cache.extend(got.into_iter().map(|(n, releases)| (n, Known { at: now(), releases })));
                let written = serde_json::to_vec(&cache).map_err(std::io::Error::from).and_then(|b| platform::fs::write_atomic(&file, &b));
                if let Err(e) = written {
                    eprintln!("package versions: cannot write {}: {e}", file.display());
                }
            }
            // Offline, or the index is down: what is known already is still shown.
            Err(e) => eprintln!("package versions: {e}"),
        }
    }
    names.iter().filter_map(|n| Some((n.clone(), cache.get(n)?.releases.clone()))).collect()
}

fn fetch(python: &Path, index: &str, names: &[&str]) -> Result<HashMap<String, Vec<Release>>, String> {
    use std::io::Write;
    use std::process::Stdio;
    // -I: nothing of the project's folder is imported.
    let mut p = pip_command(python)
        .args(["-I", "-c", FETCH_VERSIONS, index])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot run Python: {e}"))?;
    if let Some(mut i) = p.stdin.take() {
        i.write_all(names.join("\n").as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = p.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

/// What to show after a dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub name: String,
    /// The byte of the text it is drawn at.
    pub at: usize,
    pub newer: Option<Newer>,
    /// The installed version, when it is not the one the dependency names.
    pub installed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Newer {
    pub version: String,
    /// The change to the specifier: bytes of the text, and what goes there.
    pub edit: (Range<usize>, String),
}

/// Notes for `deps`, given what the index has, what is installed (normalized name → version)
/// and the version of the project's interpreter.
pub fn notes(deps: &Dependencies, releases: &HashMap<String, Vec<Release>>, installed: &HashMap<String, String>, python: &str) -> Vec<Note> {
    let interpreter = Version::parse(python);
    let runs = |r: &Release| {
        let needs = r.1.as_deref().and_then(|n| Spec::parse(n, false));
        needs.is_none_or(|n| interpreter.iter().chain(&deps.python).all(|p| n.admits(p)))
    };
    let mut out = Vec::new();
    for d in &deps.list {
        let latest = releases
            .get(&d.name)
            .into_iter()
            .flatten()
            .filter_map(|r| Some((Version::parse(&r.0).filter(|v| !v.is_prerelease() && !v.local && d.spec.may_become(v))?, r)))
            .filter(|(_, r)| runs(r))
            .max_by(|a, b| a.0.cmp(&b.0));
        let have = installed.get(&d.name).and_then(|i| Some((Version::parse(i)?, i)));
        // A range that lets the newest version in, with that version installed, is up to date.
        let done = |v: &Version| d.spec.admits(v) && have.as_ref().is_some_and(|(h, _)| h >= v);
        let newer = latest.filter(|(v, _)| !done(v)).and_then(|(_, r)| {
            Some(Newer { version: r.0.clone(), edit: d.update_to(&r.0)? })
        });
        let other = |v: &Version| if newer.is_some() { d.spec.version() != Some(v) } else { !d.spec.admits(v) };
        let installed = have.filter(|(v, _)| other(v)).map(|(_, i)| i.clone());
        if newer.is_some() || installed.is_some() {
            out.push(Note { name: d.name.clone(), at: d.at, newer, installed });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, text: &str) -> Vec<(String, String, String)> {
        let d = dependencies(Path::new(path), text);
        d.list.iter().map(|d| (d.name.clone(), text[d.range.clone()].to_string(), text[..d.at].rsplit('\n').next().unwrap().to_string())).collect()
    }

    fn list(v: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        v.iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())).collect()
    }

    #[test]
    fn requirement_lines() {
        let t = "requests==2.31.0  # why\nDjango_X[argon2] >= 4.2 , < 5 ; python_version > '3.8'\nplain\n-e .\nhashed==1.0 --hash=sha256:aa\nlong==1.0 \\\n    --hash=sha256:bb\ngit @ git+https://h/x\npar (>=1.0)\n";
        assert_eq!(
            found("requirements.txt", t),
            list(&[
                ("requests", "==2.31.0", "requests==2.31.0"),
                ("django-x", ">= 4.2 , < 5", "Django_X[argon2] >= 4.2 , < 5 ; python_version > '3.8'"),
                ("par", ">=1.0", "par (>=1.0)"),
            ])
        );
    }

    #[test]
    fn other_indexes_keep_names_private() {
        let dir = std::env::temp_dir().join(format!("litebrisk-versions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("base.txt"), "--extra-index-url https://private/simple\nx==1\n").unwrap();
        std::fs::write(dir.join("plain.txt"), "x==1\n").unwrap();
        let private = |t: &str| dependencies(&dir.join("requirements.txt"), t).private;
        for t in ["-i https://h/simple\n", "--index-url=https://h\n", "--extra-index-url https://h\na==1\n", "-f ./wheels\n", "-fwheels\n", "--no-index\n", "-r base.txt\n", "-r missing.txt\n", "-c base.txt # c\n"] {
            assert!(private(t), "{t}");
        }
        assert!(!private("a==1\n-r plain.txt\n-e .\n"));
        let _ = std::fs::remove_dir_all(&dir);
        for t in ["[[tool.uv.index]]\nurl='x'\n", "[tool.uv]\nextra-index-url = ['x']\n", "[tool.uv.pip]\nfind-links = ['x']\n", "[[tool.poetry.source]]\nname='p'\n"] {
            assert!(pyproject(t).private, "{t}");
        }
        assert_eq!(pip_index("global.timeout='60'\nglobal.index-url='https://mirror/simple'\n").as_deref(), Some("https://mirror/simple/"));
        assert_eq!(pip_index("").as_deref(), Some(PYPI));
        for t in ["user.extra-index-url='https://h'", ":env:.find-links='x'", "global.index-url='https://u:p@h/simple'", "global.index-url='http://intranet/simple'"] {
            assert_eq!(pip_index(t), None, "{t}");
        }
    }

    #[test]
    fn pyproject_tables() {
        let t = r#"[build-system]
requires = ["hatchling>=1.0"]
[project]
name = "my-app"
requires-python = ">=3.9"
version = "1.0"
dependencies = [
    "requests[socks]>=2.0",  # "not==1"
    'click~=8.0', "my-app[dev]>=1",
    "inner>=1", "own>=2",
]
[project.optional-dependencies]
dev = ["pytest==8.0"]
[project.urls]
home = ["x==1"]
[dependency-groups]
lint = [{include-group = "a==1"}, "ruff>=0.1"]
[tool.uv.sources]
inner = { workspace = true }
[tool.uv.sources.own]
git = "https://h/x"
"#;
        assert_eq!(
            found("pyproject.toml", t),
            list(&[
                ("hatchling", ">=1.0", "requires = [\"hatchling>=1.0\""),
                ("requests", ">=2.0", "    \"requests[socks]>=2.0\""),
                ("click", "~=8.0", "    'click~=8.0'"),
                ("pytest", "==8.0", "dev = [\"pytest==8.0\""),
                ("ruff", ">=0.1", "lint = [{include-group = \"a==1\"}, \"ruff>=0.1\""),
            ])
        );
        assert!(!pyproject(t).private && pyproject(t).python == Version::parse("3.9"));
        let t = "[tool.poetry.dependencies]\npython = \"^3.10\"\nrich = \"^13.0\"  # c\nuvicorn = {version = \"^0.20\", extras = [\"standard\"]}\nmine = {version = \"^1\", source = \"corp\"}\nlocal = {path = \"../x\"}\nany = \"*\"\n[tool.poetry.group.dev.dependencies]\npytest = \"8.0.0\"\n";
        assert_eq!(
            found("pyproject.toml", t),
            list(&[
                ("rich", "^13.0", "rich = \"^13.0\""),
                ("uvicorn", "^0.20", "uvicorn = {version = \"^0.20\", extras = [\"standard\"]}"),
                ("pytest", "8.0.0", "pytest = \"8.0.0\""),
            ])
        );
        assert_eq!(pyproject(t).python, Version::parse("3.10"));
    }

    #[test]
    fn what_is_offered() {
        let t = "a==1.0\nb>=1.0\nc>=1.0,<2\nd==1.0\ne==1.0\nf>=1.0\nunknown==1\n";
        let rel = |v: &[(&str, &str)]| v.iter().map(|(v, p)| Release(v.to_string(), (!p.is_empty()).then(|| p.to_string()))).collect::<Vec<_>>();
        let releases: HashMap<String, Vec<Release>> = [
            ("a", rel(&[("1.0", ""), ("1.10", ""), ("1.9", ""), ("2.0rc1", ""), ("1.11.dev1", "")])),
            ("b", rel(&[("1.0", ""), ("1.5", "")])),
            ("c", rel(&[("1.8", ""), ("2.0", "")])),
            ("d", rel(&[("1.1", ">=3.8"), ("1.2", ">=3.10"), ("1.3", ">=3.13")])),
            ("e", rel(&[("1.0", "")])),
            ("f", rel(&[("1.0", ""), ("1.4", "")])),
        ]
        .map(|(n, r)| (n.to_string(), r))
        .into();
        let installed: HashMap<String, String> = [("a", "1.0"), ("b", "1.5"), ("c", "1.5"), ("e", "0.9"), ("f", "1.2")].map(|(n, v)| (n.to_string(), v.to_string())).into();
        let mut deps = dependencies(Path::new("requirements.txt"), t);
        let shown = |deps: &Dependencies| -> Vec<(String, String, String)> {
            notes(deps, &releases, &installed, "3.12.1").into_iter().map(|n| (n.name, n.newer.map(|n| n.version).unwrap_or_default(), n.installed.unwrap_or_default())).collect()
        };
        assert_eq!(shown(&deps), list(&[("a", "1.10", ""), ("c", "1.8", "1.5"), ("d", "1.2", ""), ("e", "", "0.9"), ("f", "1.4", "1.2")]));
        // The project also supports an older Python.
        deps.python = Version::parse("3.9");
        assert!(shown(&deps).contains(&("d".into(), "1.1".into(), "".into())));
        let n = notes(&deps, &releases, &installed, "").into_iter().find(|n| n.name == "c").unwrap();
        let (r, new) = n.newer.unwrap().edit;
        let mut s = t.to_string();
        s.replace_range(r, &new);
        assert!(s.contains("\nc>=1.8,<2\n"), "{s}");
    }

    /// The fetch script against a folder that looks like an index, when a Python is there.
    #[test]
    fn a_local_index() {
        let python = Path::new("python");
        if !pip_command(python).args(["-I", "-c", "print(1)"]).output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("litebrisk-index-{}", std::process::id()));
        for (name, page) in [
            ("some-pkg", r#"{"files": [{"filename": "some_pkg-1.0-py3-none-any.whl", "requires-python": ">=3.8", "yanked": false}, {"filename": "some-pkg-1.1.tar.gz", "requires-python": null},
                {"filename": "some_pkg-1.2-py3-none-any.whl", "yanked": "broken"}, {"filename": "readme.txt"}]}"#),
            ("html", r#"<html><body><a href="../../html-2.0-py3-none-any.whl#sha256=x" data-requires-python="&gt;=3.7">x</a><a href="html-2.1.zip" data-yanked="">y</a></body></html>"#),
        ] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(name).join("index.json"), page).unwrap();
        }
        let index = format!("file:///{}/simple.json", dir.to_string_lossy().replace('\\', "/").trim_start_matches('/'));
        let got = fetch(python, &index, &["some-pkg", "html", "missing"]).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got["some-pkg"], [Release("1.0".into(), Some(">=3.8".into())), Release("1.1".into(), None)]);
        assert_eq!(got["html"], [Release("2.0".into(), Some(">=3.7".into()))]);
        assert!(!got.contains_key("missing"));
    }

    #[test]
    fn python_a_project_supports() {
        let admits = |text: &str, v: &str| requires_python(text).map(|s| s.admits(&Version::parse(v).unwrap()));
        assert_eq!(admits("[project]\nrequires-python = \">=3.9,<3.13\"  # x\n", "3.12.1"), Some(true));
        assert_eq!(admits("[project]\r\nrequires-python = '>=3.9,<3.13'\r\n", "3.13.0"), Some(false));
        assert_eq!(admits("[tool.poetry.dependencies]\npython = \"^3.11\"\n", "3.13.0"), Some(true));
        assert_eq!(admits("[tool.black]\nrequires-python = \">=3.9\"\n", "3.9"), None);
        assert_eq!(admits("[project]\nrequires-python = 3\n", "3.9"), None);
    }

    #[test]
    fn a_pipfile() {
        let text = "[[source]]\nurl = \"https://pypi.org/simple\"\n\n[packages]\nrequests = \"*\"  # http\nflask = \"==3.0\"\n\"ruamel.yaml\" = \">=0.17,<1\"\nuvicorn = {version = \"*\", extras = [\"standard\", \"x\"]}\npywin32 = {version = \">=300\", markers = \"sys_platform == 'win32'\"}\nmine = {git = \"https://h/x.git\", ref = \"main\"}\nlocal = {editable = true, path = \".\"}\n\n[dev-packages]\npytest = \"*\"\n\n[requires]\npython_version = \"3.12\"\n";
        let (specs, skipped) = pipfile(text);
        assert_eq!(specs, ["requests", "flask==3.0", "ruamel.yaml>=0.17,<1", "uvicorn[standard,x]", "pywin32>=300 ; sys_platform == 'win32'", "pytest"]);
        assert_eq!(skipped, ["mine", "local"]);
        assert_eq!(pipfile("[packages\n= {\n"), (vec![], vec![]));
    }
}
