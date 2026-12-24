//! A new version of the project's package: where its number stands, the next one, the text of
//! the changelog from the commits, and the commands that build and publish it with the tool the
//! project uses. Nothing is run here.

use crate::env::version::Version;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A place with the version of the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Relative to the project, with `/`.
    pub file: String,
    /// 0-based.
    pub line: usize,
    pub version: String,
    /// Of the number in the file's text.
    range: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// `None`: the version comes from the git tag (setuptools-scm, hatch-vcs).
    pub version: Option<String>,
    pub from_tag: bool,
    pub places: Vec<Place>,
}

/// The string at the start of `s`: its text without quotes and where that is.
fn string(s: &str) -> Option<Range<usize>> {
    let lead = s.len() - s.trim_start().len();
    let q = s[lead..].chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let from = lead + 1;
    Some(from..from + s[from..].find(q)?)
}

/// A line of an ini or TOML text: its number, its offset, its section and its text.
fn lines(text: &str) -> impl Iterator<Item = (usize, usize, &str, &str)> {
    let mut at = 0;
    let mut section = "";
    text.split_inclusive('\n').enumerate().map(move |(n, raw)| {
        let from = at;
        at += raw.len();
        let l = raw.trim_end();
        if let Some(s) = l.trim().strip_prefix('[').and_then(|s| s.split(']').next()).filter(|_| !raw.starts_with([' ', '\t'])) {
            section = s.trim();
        }
        (n, from, section, l)
    })
}

/// `key = value` in `section`: the line, and where the value is in the text.
fn value(text: &str, section: &str, key: &str) -> Option<(usize, Range<usize>)> {
    lines(text).filter(|(_, _, s, _)| *s == section).find_map(|(n, from, _, l)| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| (n, from + k.len() + 1..from + k.len() + 1 + v.len()))
    })
}

/// A quoted value of a TOML key.
fn quoted(text: &str, section: &str, key: &str) -> Option<(usize, Range<usize>)> {
    let (n, r) = value(text, section, key)?;
    let s = string(&text[r.clone()])?;
    Some((n, r.start + s.start..r.start + s.end))
}

/// `__version__ = "1.2"` or `version="1.2"` in Python code.
fn in_code(text: &str, name: &str) -> Option<(usize, Range<usize>)> {
    let mut at = 0;
    for (n, l) in text.split_inclusive('\n').enumerate() {
        let from = at;
        at += l.len();
        let t = l.trim_start();
        // `__version__` stands at the top level, `version=` is an argument of `setup()`.
        let Some(rest) = t.strip_prefix(name).filter(|_| name != "__version__" || t.len() == l.len()) else { continue };
        // `__version__: str = "1.2"`
        let rest = rest.trim_start();
        let Some(eq) = rest.find('=').filter(|i| *i == 0 || rest.starts_with(':')) else { continue };
        let value = &rest[eq + 1..];
        let start = from + l.len() - value.len();
        if let Some(r) = string(value) {
            return Some((n, start + r.start..start + r.end));
        }
    }
    None
}

/// The package of the project at `root`; `None` when nothing says that it is one. Reads
/// files.
pub fn read(root: &Path) -> Option<Package> {
    let read = |f: &str| std::fs::read_to_string(root.join(f)).ok();
    let mut p = Package::default();
    let add = |p: &mut Package, file: &str, text: &str, found: Option<(usize, Range<usize>)>| {
        let Some((line, range)) = found else { return };
        let version = text[range.clone()].to_string();
        if Version::parse(&version).is_some() && !p.places.iter().any(|x| x.file == file && x.range == range) {
            p.places.push(Place { file: file.to_string(), line, version, range });
        }
    };
    let pyproject = read("pyproject.toml").unwrap_or_default();
    // Files the build tool is told to read the version from.
    let mut named: Vec<String> = Vec::new();
    for section in ["project", "tool.poetry"] {
        if let Some((_, r)) = quoted(&pyproject, section, "name").filter(|_| p.name.is_empty()) {
            p.name = pyproject[r].to_string();
        }
        add(&mut p, "pyproject.toml", &pyproject, quoted(&pyproject, section, "version"));
    }
    if let Some((_, r)) = quoted(&pyproject, "tool.hatch.version", "path") {
        named.push(pyproject[r].to_string());
    }
    let hatch_vcs = quoted(&pyproject, "tool.hatch.version", "source").is_some_and(|(_, r)| &pyproject[r] == "vcs");
    p.from_tag = hatch_vcs || lines(&pyproject).any(|(_, _, s, _)| s == "tool.setuptools_scm");

    let cfg = read("setup.cfg").unwrap_or_default();
    if let Some((_, r)) = value(&cfg, "metadata", "name").filter(|_| p.name.is_empty()) {
        p.name = cfg[r].trim().to_string();
    }
    let trimmed = value(&cfg, "metadata", "version").map(|(n, r)| {
        let s = &cfg[r.clone()];
        let start = r.start + s.len() - s.trim_start().len();
        (n, start..start + s.trim().len())
    });
    add(&mut p, "setup.cfg", &cfg, trimmed);

    let setup = read("setup.py").unwrap_or_default();
    if setup.contains("setup(") {
        add(&mut p, "setup.py", &setup, in_code(&setup, "version"));
        if let Some((_, r)) = in_code(&setup, "name").filter(|_| p.name.is_empty()) {
            p.name = setup[r].to_string();
        }
        p.from_tag |= setup.contains("use_scm_version");
    }
    if p.name.is_empty() {
        return None;
    }

    // The package's own number.
    let module = p.name.replace(['-', '.'], "_");
    for dir in [format!("src/{module}"), module.clone(), format!("src/{}", module.to_lowercase()), module.to_lowercase()] {
        named.extend(["__init__.py", "_version.py", "__version__.py", "version.py", "__about__.py"].map(|f| format!("{dir}/{f}")));
    }
    named.push(format!("{module}.py"));
    let mut seen: Vec<PathBuf> = Vec::new();
    for file in named {
        let path = root.join(&file);
        // Names that differ in case are one file on some systems.
        let Ok(real) = path.canonicalize() else { continue };
        if seen.contains(&real) || !real.starts_with(root.canonicalize().unwrap_or_default()) {
            continue;
        }
        seen.push(real);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let own = in_code(&text, "__version__").or_else(|| in_code(&text, "VERSION"));
            // A file setuptools-scm writes is not in git and not ours to change.
            if !(p.from_tag && text.contains("file generated by")) {
                add(&mut p, &file, &text, own);
            }
        }
    }
    p.version = p.places.first().map(|x| x.version.clone());
    Some(p)
}

/// Writes `version` at `places`. A file that changed since is not written: the error names it.
pub fn write(root: &Path, places: &[Place], version: &str) -> Result<(), String> {
    let mut files: Vec<(String, String)> = Vec::new();
    for p in places {
        let i = match files.iter().position(|(f, _)| *f == p.file) {
            Some(i) => i,
            None => {
                files.push((p.file.clone(), std::fs::read_to_string(root.join(&p.file)).map_err(|e| format!("{}: {e}", p.file))?));
                files.len() - 1
            }
        };
        if files[i].1.get(p.range.clone()) != Some(p.version.as_str()) {
            return Err(i18n::trf("{file} has changed: start again", &[("file", &p.file)]));
        }
    }
    for (file, text) in &mut files {
        let mut own: Vec<&Place> = places.iter().filter(|p| p.file == *file).collect();
        // From the end, so the places before stay where they are.
        own.sort_by_key(|p| std::cmp::Reverse(p.range.start));
        own.iter().for_each(|p| text.replace_range(p.range.clone(), version));
    }
    for (file, text) in files {
        platform::fs::write_atomic(&root.join(&file), text.as_bytes()).map_err(|e| format!("{file}: {e}"))?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bump {
    Patch,
    Minor,
    Major,
}

/// The version after `now`; of a pre-release, the release it leads to.
pub fn next(now: &str, bump: Bump) -> Option<String> {
    // An epoch (`1!2.0`) is written by hand.
    let v = Version::parse(now).filter(|_| !now.contains('!'))?;
    let numbers: String = now.trim().trim_start_matches('v').chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut n: Vec<u64> = numbers.trim_end_matches('.').split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    while n.len() < 3 {
        n.push(0);
    }
    if !v.is_prerelease() || bump != Bump::Patch {
        let i = match bump {
            Bump::Major => 0,
            Bump::Minor => 1,
            Bump::Patch => n.len() - 1,
        };
        n[i] = n[i].checked_add(1)?;
        n[i + 1..].fill(0);
    }
    Some(n.iter().map(u64::to_string).collect::<Vec<_>>().join("."))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadVersion {
    /// Not a version of PEP 440.
    NotAVersion,
    /// Not after the one there is.
    NotNewer,
    /// PyPI does not take `1.0+local`.
    Local,
}

pub fn check(new: &str, now: Option<&str>) -> Option<BadVersion> {
    let Some(v) = Version::parse(new).filter(|_| new.trim() == new && !new.starts_with('v')) else { return Some(BadVersion::NotAVersion) };
    if v.local {
        return Some(BadVersion::Local);
    }
    now.and_then(Version::parse).is_some_and(|n| v <= n).then_some(BadVersion::NotNewer)
}

/// The tag of `version`, written as the last tag is: `v1.2`, `1.2`, `pkg-1.2`.
pub fn tag(version: &str, last: Option<&str>) -> String {
    let prefix = last.map_or("v", |t| &t[..t.find(|c: char| c.is_ascii_digit()).unwrap_or(0)]);
    format!("{prefix}{version}")
}

// --- The changelog ----------------------------------------------------------------------

/// The changelog there is, as a file name in the project's folder.
pub fn changelog_file(root: &Path) -> Option<String> {
    let names = ["CHANGELOG", "CHANGES", "HISTORY", "NEWS"];
    let mut found: Vec<String> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.split_once('.').is_some_and(|(stem, ext)| names.contains(&stem.to_uppercase().as_str()) && ext.eq_ignore_ascii_case("md"))).collect();
    found.sort();
    found.into_iter().next()
}

/// The subjects of commits as the lines of a changelog; merges and the commits of releases
/// say nothing to a user.
pub fn entries(subjects: &[String], package: &str) -> String {
    let package = package.to_lowercase();
    let skip = |s: &str| {
        let l = s.to_lowercase();
        let bare = l.trim_start_matches("chore: ").trim_start_matches("chore(release): ");
        // `Release 1.2`, `my-package 1.2`, `v1.2`
        let of_release = match bare.split_once(' ') {
            Some((word, version)) => (["release", "version"].contains(&word) || word == package) && Version::parse(version).is_some(),
            None => Version::parse(bare).is_some(),
        };
        of_release || l.starts_with("merge ") || bare.starts_with("bump version")
    };
    let mut seen: Vec<&str> = Vec::new();
    for s in subjects.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && !skip(s)) {
        if !seen.contains(&s) {
            seen.push(s);
        }
    }
    seen.iter().map(|s| format!("- {s}\n")).collect()
}

fn is_unreleased(l: &str) -> bool {
    l.starts_with("## ") && l.to_lowercase().contains("unreleased")
}

/// What stands under "Unreleased" in the changelog.
pub fn unreleased(text: &str) -> Option<String> {
    let mut it = text.lines().skip_while(|l| !is_unreleased(l));
    it.next()?;
    let body: Vec<&str> = it.take_while(|l| !l.starts_with("## ")).collect();
    let body = body.join("\n").trim().to_string();
    (!body.is_empty()).then(|| body + "\n")
}

/// The changelog with a section for `version`: over the last one, or in place of what was
/// under "Unreleased", whose heading stays. `text` empty: a new file.
pub fn with_section(text: &str, version: &str, date: &str, body: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let body = body.trim();
    // Headings with the version in brackets stay so.
    let brackets = text.lines().any(|l| l.starts_with("## [") && !is_unreleased(l));
    let heading = if brackets { format!("## [{version}] - {date}") } else { format!("## {version} - {date}") };
    let section = format!("{heading}\n\n{body}\n");
    let all: Vec<&str> = text.lines().collect();
    let is_heading = |l: &str| l.starts_with("## ");
    let mut out: Vec<String>;
    if all.iter().all(|l| l.trim().is_empty()) {
        out = vec!["# Changelog".into(), String::new()];
        out.push(section);
    } else {
        let at = all.iter().position(|l| is_heading(l)).unwrap_or(all.len());
        let (upto, from) = if all.get(at).is_some_and(|l| is_unreleased(l)) {
            (at + 1, all[at + 1..].iter().position(|l| is_heading(l)).map_or(all.len(), |i| at + 1 + i))
        } else {
            (at, at)
        };
        out = all[..upto].iter().map(|l| l.to_string()).collect();
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(section);
        out.extend(all[from..].iter().map(|l| l.to_string()));
    }
    let joined = out.join("\n");
    let joined = joined.trim_end().to_string() + "\n";
    if eol == "\n" { joined } else { joined.replace('\n', eol) }
}

// --- Build and publish ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Uv,
    Poetry,
    Hatch,
    /// `python -m build` and `python -m twine`.
    Build,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Uv => "uv",
            Tool::Poetry => "Poetry",
            Tool::Hatch => "hatch",
            Tool::Build => "build",
        }
    }

    /// The tool a project uses.
    pub fn of(root: &Path) -> Tool {
        let text = std::fs::read_to_string(root.join("pyproject.toml")).unwrap_or_default();
        let backend = quoted(&text, "build-system", "build-backend").map_or("", |(_, r)| &text[r]);
        match crate::pyproj::detect(root) {
            Some(crate::pyproj::Manager::Uv) => Tool::Uv,
            Some(crate::pyproj::Manager::Poetry) => Tool::Poetry,
            None if backend.starts_with("uv_build") => Tool::Uv,
            None if backend.starts_with("poetry") => Tool::Poetry,
            None if backend.starts_with("hatchling") && lines(&text).any(|(_, _, s, _)| s.starts_with("tool.hatch.envs")) => Tool::Hatch,
            None => Tool::Build,
        }
    }

    /// The program of the tool; `None` when it is not on this computer.
    pub fn program(self, python: Option<&Path>) -> Option<PathBuf> {
        match self {
            Tool::Uv => crate::pyproj::find_tool(crate::pyproj::Manager::Uv, python),
            Tool::Poetry => crate::pyproj::find_tool(crate::pyproj::Manager::Poetry, python),
            Tool::Hatch => platform::process::on_path("hatch"),
            Tool::Build => python.map(Path::to_path_buf),
        }
    }

    /// The packages of the project's environment it needs to build and to publish.
    pub fn packages(self) -> &'static [(&'static str, bool)] {
        match self {
            Tool::Build => &[("build", false), ("twine", true)],
            _ => &[],
        }
    }

    pub fn build(self, root: &Path, program: &Path) -> Command {
        let mut c = crate::env::pip_command(program);
        match self {
            Tool::Build => c.args(["-m", "build"]),
            _ => c.arg("build"),
        };
        c.current_dir(root);
        c
    }

    /// Uploads `files`. The token is not in the command: the tool takes it from its own
    /// storage, or from the variables of [`Tool::token_env`].
    pub fn publish(self, root: &Path, program: &Path, index: Index, files: &[PathBuf]) -> Command {
        let mut c = crate::env::pip_command(program);
        let test = index == Index::TestPyPi;
        match self {
            Tool::Uv => {
                c.arg("publish");
                if test {
                    c.args(["--publish-url", TEST_UPLOAD]);
                }
                c.args(files);
            }
            // Poetry takes what is in `dist` for the version of the project.
            Tool::Poetry => {
                c.args(["publish", "--no-interaction"]);
                if test {
                    c.args(["--repository", "testpypi"]).env("POETRY_REPOSITORIES_TESTPYPI_URL", TEST_UPLOAD);
                }
            }
            Tool::Hatch => {
                c.args(["publish", "--no-prompt"]);
                if test {
                    c.args(["--repo", "test"]);
                }
                c.args(files);
            }
            Tool::Build => {
                c.args(["-m", "twine", "upload", "--non-interactive"]);
                if test {
                    c.args(["--repository", "testpypi"]);
                }
                c.args(files);
            }
        }
        c.current_dir(root);
        c
    }

    /// The variables that give the tool a token for one run.
    pub fn token_env(self, index: Index, token: &str) -> Vec<(&'static str, String)> {
        let user = "__token__".to_string();
        match (self, index) {
            (Tool::Uv, _) => vec![("UV_PUBLISH_TOKEN", token.into())],
            (Tool::Poetry, Index::PyPi) => vec![("POETRY_PYPI_TOKEN_PYPI", token.into())],
            (Tool::Poetry, Index::TestPyPi) => vec![("POETRY_PYPI_TOKEN_TESTPYPI", token.into())],
            (Tool::Hatch, _) => vec![("HATCH_INDEX_USER", user), ("HATCH_INDEX_AUTH", token.into())],
            (Tool::Build, _) => vec![("TWINE_USERNAME", user), ("TWINE_PASSWORD", token.into())],
        }
    }
}

const TEST_UPLOAD: &str = "https://test.pypi.org/legacy/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Index {
    TestPyPi,
    PyPi,
}

impl Index {
    pub fn title(self) -> &'static str {
        match self {
            Index::TestPyPi => "TestPyPI",
            Index::PyPi => "PyPI",
        }
    }

    /// The name of its token in the saved passwords; a token may be for one project only.
    pub fn token_id(self, package: &str) -> String {
        format!("pypi-token:{}:{}", if self == Index::PyPi { "pypi" } else { "testpypi" }, normal(package))
    }

    pub fn page(self, package: &str, version: &str) -> String {
        let host = if self == Index::PyPi { "pypi.org" } else { "test.pypi.org" };
        format!("https://{host}/project/{}/{version}/", normal(package))
    }
}

fn normal(name: &str) -> String {
    name.to_lowercase().replace(['_', '.'], "-")
}

/// The files of `version` in `dist`: the wheels and the source archive, not those of older
/// versions.
pub fn built(root: &Path, package: &str, version: &str) -> Vec<PathBuf> {
    let Some(want) = Version::parse(version) else { return Vec::new() };
    let mut out: Vec<PathBuf> = std::fs::read_dir(root.join("dist"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            let stem = name.strip_suffix(".tar.gz").or_else(|| name.strip_suffix(".whl"));
            // `my_pkg-1.0-py3-none-any.whl`, `my-pkg-1.0.tar.gz`
            stem.is_some_and(|s| {
                let is_wheel = name.ends_with(".whl");
                let (n, v) = if is_wheel { s.split_once('-').map(|(n, r)| (n, r.split('-').next().unwrap_or(r))) } else { s.rsplit_once('-') }.unwrap_or_default();
                normal(n) == normal(package) && Version::parse(v).is_some_and(|v| v == want)
            })
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("litebrisk release é {name} {}", std::process::id()));
        for (f, t) in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
        root
    }

    #[test]
    fn versions_wherever_they_stand() {
        let root = project(
            "all",
            &[
                ("pyproject.toml", "[build-system]\r\nrequires = []\r\n[project]\r\nname = \"My-Pkg\"  # x\r\nversion = '1.2.3'\r\n[tool.x]\r\nversion = \"9\"\r\n"),
                ("setup.cfg", "[metadata]\nname = my-pkg\nversion = 1.2.3\n[options]\nversion = 5\n"),
                ("setup.py", "from setuptools import setup\nsetup(\n    name='my-pkg',\n    version = \"1.2.0\",\n)\n"),
                ("src/My_Pkg/__init__.py", "'''é'''\n__version__: str = \"1.2.3\"\n"),
            ],
        );
        let p = read(&root).unwrap();
        assert_eq!((p.name.as_str(), p.version.as_deref(), p.from_tag), ("My-Pkg", Some("1.2.3"), false));
        let shown: Vec<(&str, usize, &str)> = p.places.iter().map(|x| (x.file.as_str(), x.line, x.version.as_str())).collect();
        assert_eq!(shown, [("pyproject.toml", 4, "1.2.3"), ("setup.cfg", 2, "1.2.3"), ("setup.py", 3, "1.2.0"), ("src/My_Pkg/__init__.py", 1, "1.2.3")]);
        write(&root, &p.places, "2.0.0rc1").unwrap();
        assert!(std::fs::read_to_string(root.join("pyproject.toml")).unwrap().contains("version = '2.0.0rc1'\r\n[tool.x]\r\nversion = \"9\""));
        assert!(std::fs::read_to_string(root.join("src/My_Pkg/__init__.py")).unwrap().ends_with("é'''\n__version__: str = \"2.0.0rc1\"\n"));
        assert!(write(&root, &p.places, "3").unwrap_err().contains("pyproject.toml"));
        assert!(read(&root).unwrap().places.iter().all(|x| x.version == "2.0.0rc1"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(read(&root), None);
    }

    #[test]
    fn versions_from_elsewhere() {
        let root = project("hatch", &[("pyproject.toml", "[project]\nname='a.b'\ndynamic=['version']\n[tool.hatch.version]\npath = 'lib/about.py'\n"), ("lib/about.py", "__version__ = '0.1'\n")]);
        assert_eq!(read(&root).unwrap().places[0].file, "lib/about.py");
        std::fs::write(root.join("pyproject.toml"), "[project]\nname='a'\n[tool.setuptools_scm]\n").unwrap();
        let p = read(&root).unwrap();
        assert_eq!((p.version, p.from_tag, p.places.len()), (None, true, 0));
        std::fs::write(root.join("pyproject.toml"), "[tool.black]\nline-length = 1\n").unwrap();
        assert_eq!(read(&root), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn next_versions() {
        let all = |v: &str| [Bump::Patch, Bump::Minor, Bump::Major].map(|b| next(v, b).unwrap_or_default());
        assert_eq!(all("1.2.3"), ["1.2.4", "1.3.0", "2.0.0"]);
        assert_eq!(all("0.9"), ["0.9.1", "0.10.0", "1.0.0"]);
        assert_eq!(all("2.0.0rc1"), ["2.0.0", "2.1.0", "3.0.0"]);
        assert_eq!(all("2025.1.2.3"), ["2025.1.2.4", "2025.2.0.0", "2026.0.0.0"]);
        assert_eq!(all("x"), ["", "", ""]);
        assert_eq!(check("1.3", Some("1.2.9")), None);
        assert_eq!(check("1.2", Some("1.2.0")), Some(BadVersion::NotNewer));
        assert_eq!(check("1.2+x", None), Some(BadVersion::Local));
        for bad in ["", "v1.0", "one", " 1.0"] {
            assert_eq!(check(bad, None), Some(BadVersion::NotAVersion), "{bad}");
        }
        assert_eq!([tag("2.0", Some("v1.9")), tag("2.0", Some("1.9")), tag("2.0", Some("pkg-1")), tag("2.0", None), tag("2.0", Some("nightly"))], ["v2.0", "2.0", "pkg-2.0", "v2.0", "2.0"]);
    }

    #[test]
    fn a_changelog_from_commits() {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(entries(&s(&["Add é", "Merge branch 'x'", "Release 1.2", "Release notes in the window", "v1.2", "chore: bump version to 3", "Fix", "Fix", "pkg 1.0"]), "pkg"), "- Add é\n- Release notes in the window\n- Fix\n");
        assert_eq!(with_section("", "1.0", "2025-01-02", "- a\n"), "# Changelog\n\n## 1.0 - 2025-01-02\n\n- a\n");
        let old = "# Changes\r\n\r\nAbout.\r\n\r\n## [0.9] - x\r\n\r\n- old\r\n";
        assert_eq!(with_section(old, "1.0", "d", "- a"), "# Changes\r\n\r\nAbout.\r\n\r\n## [1.0] - d\r\n\r\n- a\r\n\r\n## [0.9] - x\r\n\r\n- old\r\n");
        let next = "# C\n\n## [Unreleased]\n\n### Added\n- new\n\n## 0.9\n- old\n";
        assert_eq!(unreleased(next).unwrap(), "### Added\n- new\n");
        assert_eq!(with_section(next, "1.0", "d", "### Added\n- new\n"), "# C\n\n## [Unreleased]\n\n## 1.0 - d\n\n### Added\n- new\n\n## 0.9\n- old\n");
        assert_eq!(unreleased("## 1.0\n- a\n"), None);
        assert_eq!(with_section("Only words\n", "1.0", "d", "- a"), "Only words\n\n## 1.0 - d\n\n- a\n");
    }

    #[test]
    fn tools_and_what_they_run() {
        let root = project("tool", &[("pyproject.toml", "[build-system]\nbuild-backend = \"hatchling.build\"\n[tool.hatch.envs.x]\n")]);
        assert_eq!(Tool::of(&root), Tool::Hatch);
        std::fs::write(root.join("pyproject.toml"), "[build-system]\nbuild-backend = \"uv_build\"\n").unwrap();
        assert_eq!(Tool::of(&root), Tool::Uv);
        std::fs::write(root.join("pyproject.toml"), "[build-system]\nbuild-backend = \"setuptools.build_meta\"\n").unwrap();
        assert_eq!(Tool::of(&root), Tool::Build);
        let files = [PathBuf::from("dist/a.whl")];
        let line = |t: Tool, i: Index| crate::env::logged::command_line(&t.publish(&root, Path::new("tool"), i, &files));
        assert_eq!(line(Tool::Uv, Index::TestPyPi), "tool publish --publish-url https://test.pypi.org/legacy/ dist/a.whl");
        assert_eq!(line(Tool::Build, Index::PyPi), "tool -m twine upload --non-interactive dist/a.whl");
        for t in [Tool::Uv, Tool::Poetry, Tool::Hatch, Tool::Build] {
            for i in [Index::PyPi, Index::TestPyPi] {
                assert!(t.token_env(i, "pypi-secret").iter().any(|(_, v)| v == "pypi-secret"));
                assert!(!line(t, i).contains("pypi-secret"));
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_the_files_of_this_version() {
        let root = project("dist", &[("dist/my_pkg-1.0.0-py3-none-any.whl", ""), ("dist/my-pkg-1.0.0.tar.gz", ""), ("dist/my_pkg-0.9-py3-none-any.whl", ""), ("dist/other-1.0.0.tar.gz", ""), ("dist/my_pkg-1.0.0.txt", "")]);
        let names: Vec<String> = built(&root, "My.Pkg", "1.0").iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["my-pkg-1.0.0.tar.gz", "my_pkg-1.0.0-py3-none-any.whl"]);
        assert!(built(&root, "my-pkg", "2.0").is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
