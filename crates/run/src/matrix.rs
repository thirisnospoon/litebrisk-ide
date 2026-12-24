//! The same tests on several Pythons: the environments a project has for them (its own, those
//! of tox and nox, interpreters of this computer that have pytest), one run after another, and
//! the outcomes in one table, the tests that differ first.

use crate::env::logged::{self, Failure, Log};
use crate::env::versions::requires_python;
use crate::pytest::{TestFeed, TestStatus, TestTree};
use crate::{InterpKind, Interpreter, RunConfig, RunKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

/// The versions of Python that are asked for when a project does not say which.
pub const VERSIONS: [&str; 5] = ["3.10", "3.11", "3.12", "3.13", "3.14"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Made for the project: `.venv`, a conda environment.
    Project,
    Tox(String),
    Nox(String),
    /// Made by [`make`].
    Made,
    /// An interpreter of this computer.
    System,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Env {
    /// `3.12`
    pub version: String,
    /// `3.12.4`
    pub full: String,
    pub python: PathBuf,
    pub origin: Origin,
    /// The runner of the tests is installed in it.
    pub ready: bool,
}

/// What there is to run on, and what is missing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// By version; for one version the project's own first.
    pub envs: Vec<Env>,
    /// Versions the project allows and this computer has no interpreter of.
    pub missing: Vec<String>,
    /// Environments of the tox and nox configurations that are not made yet.
    pub declared: Vec<String>,
}

/// `py{310,311}-{a,b}, lint` as the names it stands for.
pub fn expand(list: &str) -> Vec<String> {
    /// More names than this are not a list a person wrote.
    const MOST: usize = 200;
    let mut out = Vec::new();
    let (mut depth, mut item) = (0usize, String::new());
    let mut items = Vec::new();
    for line in list.lines() {
        for c in line.split('#').next().unwrap_or_default().chars().chain(['\n']) {
            match c {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                ',' | '\n' if depth == 0 => {
                    items.push(std::mem::take(&mut item));
                    continue;
                }
                _ => {}
            }
            item.push(c);
        }
    }
    items.push(item);
    for i in items {
        let mut names = vec![String::new()];
        let mut rest = i.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            let (choices, after) = after.split_once('}').unwrap_or((after, ""));
            let next: Vec<String> = names.iter().flat_map(|n| choices.split(',').map(move |c| format!("{n}{before}{}", c.trim()))).take(MOST).collect();
            (names, rest) = (next, after);
        }
        out.extend(names.into_iter().map(|n| format!("{n}{rest}").trim().to_string()).filter(|n| !n.is_empty()));
    }
    out.truncate(MOST);
    out
}

/// `py312-django5` → `3.12`.
fn version_of(name: &str) -> Option<String> {
    name.split(['-', '_']).find_map(|p| {
        let v = p.strip_prefix("py").unwrap_or(p).replace('.', "");
        let minor = v.strip_prefix('3').filter(|m| !m.is_empty() && m.len() <= 2 && m.bytes().all(|b| b.is_ascii_digit()))?;
        Some(format!("3.{minor}"))
    })
}

/// The environments the project's tox configuration names, those with a version of Python.
pub fn tox_envs(root: &Path) -> Vec<String> {
    let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap_or_default();
    let mut lists = Vec::new();
    // tox.ini and setup.cfg: the value may go on in indented lines.
    for (file, section) in [("tox.ini", "[tox]"), ("setup.cfg", "[tox:tox]")] {
        let (mut inside, mut value) = (false, None::<String>);
        for l in read(file).lines() {
            if l.starts_with('[') {
                inside = l.trim() == section;
                lists.extend(value.take());
            } else if inside && l.starts_with([' ', '\t']) {
                if let Some(v) = value.as_mut() {
                    v.push('\n');
                    v.push_str(l.trim());
                }
            } else {
                lists.extend(value.take());
                value = l.split_once('=').filter(|(k, _)| inside && matches!(k.trim(), "envlist" | "env_list")).map(|(_, v)| v.trim().to_string());
            }
        }
        lists.extend(value);
    }
    // tox.toml and pyproject.toml: a list of strings.
    for file in ["tox.toml", "pyproject.toml"] {
        let text = read(file);
        let mut section = "";
        for (at, l) in text.match_indices('\n').map(|(i, _)| i + 1).chain([0]).collect::<BTreeSet<_>>().into_iter().map(|i| (i, text[i..].lines().next().unwrap_or_default())) {
            if l.trim_start().starts_with('[') {
                section = l.trim();
            } else if l.split_once('=').is_some_and(|(k, _)| k.trim() == "env_list") && (file == "tox.toml" && section.is_empty() || section == "[tool.tox]") {
                let list = text[at..].split_once('[').map_or("", |(_, r)| r.split(']').next().unwrap_or_default());
                lists.extend(list.split(['"', '\'']).skip(1).step_by(2).map(str::to_string));
            }
        }
    }
    let mut out: Vec<String> = lists.iter().flat_map(|l| expand(l)).filter(|n| version_of(n).is_some()).collect();
    let mut seen = BTreeSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

/// Environments made by tox or nox: the folders in `.tox` / `.nox`.
fn made_by(root: &Path, folder: &str) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(root.join(folder))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), crate::venv_python(&e.path())?)))
        .collect();
    out.sort();
    out
}

/// Where the environments made for this are: outside the project.
pub fn own_dir(root: &Path, version: &str) -> PathBuf {
    project::state_file(root, "pythons").join(version)
}

fn has_runner(python: &Path, kind: RunKind) -> bool {
    match kind {
        // An interpreter that is no virtual environment is asked. It starts in its own folder:
        // `-c` looks for modules in the current one first.
        RunKind::Pytest => crate::pytest::has_package(python, "pytest").unwrap_or_else(|| {
            let mut c = std::process::Command::new(python);
            c.args(["-c", "import importlib.util as u; print(u.find_spec('pytest') is not None)"]);
            if let Some(d) = python.parent() {
                c.current_dir(d);
            }
            crate::interp::output_within(&mut c, std::time::Duration::from_secs(10)).is_some_and(|o| o.trim() == "True")
        }),
        // They come with Python.
        _ => true,
    }
}

/// Looks for the environments. Starts processes: not for the UI thread.
pub fn find(root: &Path, kind: RunKind) -> Found {
    let known = crate::discover_all(root);
    let project = crate::project_venvs(root);
    let mut envs: Vec<Env> = Vec::new();
    let mut add = |i: Interpreter, origin: Origin| {
        if i.version.is_empty() || envs.iter().any(|e| crate::interp::same_python(&e.python, &i.path)) {
            return;
        }
        envs.push(Env { version: i.short_version(), ready: has_runner(&i.path, kind), full: i.version, python: i.path, origin });
    };
    let of_dir = |python: PathBuf| {
        let version = Interpreter::venv_dir_of(&python).map(|d| crate::venv_version(&d)).unwrap_or_default();
        Interpreter { path: python, version, kind: InterpKind::Venv }
    };
    for i in &project {
        add(i.clone(), Origin::Project);
    }
    for (name, python) in made_by(root, ".tox") {
        add(of_dir(python), Origin::Tox(name));
    }
    for (name, python) in made_by(root, ".nox") {
        add(of_dir(python), Origin::Nox(name));
    }
    for v in VERSIONS {
        if let Some(python) = crate::venv_python(&own_dir(root, v)) {
            add(of_dir(python), Origin::Made);
        }
    }
    for i in known {
        let origin = if i.kind == InterpKind::System { Origin::System } else { Origin::Project };
        // Environments of other projects say nothing about this one.
        if origin == Origin::System || Interpreter::venv_dir_of(&i.path).is_some_and(|d| d.starts_with(root)) {
            add(i, origin);
        }
    }
    let rank = |o: &Origin| match o {
        Origin::Project => 0,
        Origin::Tox(_) | Origin::Nox(_) => 1,
        Origin::Made => 2,
        Origin::System => 3,
    };
    let minor = |v: &str| v.split('.').nth(1).and_then(|m| m.parse::<u32>().ok()).unwrap_or(0);
    envs.sort_by_key(|e| (minor(&e.version), rank(&e.origin)));
    // A bare interpreter has nothing to offer when its version has an environment.
    let ready: BTreeSet<String> = envs.iter().filter(|e| e.ready && e.origin != Origin::System).map(|e| e.version.clone()).collect();
    envs.retain(|e| e.origin != Origin::System || !ready.contains(&e.version));

    let allowed = std::fs::read_to_string(root.join("pyproject.toml")).ok().and_then(|t| requires_python(&t));
    let admits = |v: &str| allowed.as_ref().is_none_or(|s| crate::env::version::Version::parse(&format!("{v}.99")).is_none_or(|v| s.admits(&v)));
    let missing = VERSIONS.iter().filter(|v| admits(v) && !envs.iter().any(|e| e.version == **v)).map(|v| v.to_string()).collect();
    let made: Vec<String> = made_by(root, ".tox").into_iter().map(|(n, _)| n).collect();
    let declared = tox_envs(root).into_iter().filter(|n| !made.contains(n)).collect();
    Found { envs, missing, declared }
}

/// The commands that make an environment with the runner and what the project asks for: with
/// uv when there is one (it can also get a Python that is not installed), else with `base`.
pub fn make_commands(root: &Path, version: &str, base: Option<&Path>, uv: Option<&Path>) -> Option<Vec<Command>> {
    let dir = own_dir(root, version);
    let layout = platform::python::Layout::host();
    let python = layout.venv_pythons(&dir).into_iter().next()?;
    let mut packages: Vec<String> = Vec::new();
    match crate::env::venv::requirements(root) {
        Some(crate::env::venv::Requirements::File(f)) => packages.extend(["-r".into(), f.to_string_lossy().into_owned()]),
        Some(crate::env::venv::Requirements::Pyproject(d)) => packages.extend(d),
        None => {}
    }
    packages.push("pytest".into());
    let mut out = Vec::new();
    if let Some(uv) = uv {
        let mut c = crate::env::pip_command(uv);
        c.args(["venv", "--clear", "--python", version]).arg(&dir);
        out.push(c);
        let mut c = crate::env::pip_command(uv);
        c.args(["pip", "install", "--python"]).arg(&python).args(packages).current_dir(root);
        out.push(c);
    } else {
        let mut c = crate::env::pip_command(base?);
        c.args(["-m", "venv", "--clear"]).arg(&dir);
        out.push(c);
        let mut c = crate::env::pip_command(&python);
        c.args(["-m", "pip", "install"]).args(packages).current_dir(root);
        out.push(c);
    }
    Some(out)
}

/// Runs the commands of [`make_commands`]; a folder half made is removed.
pub fn make(root: &Path, version: &str, commands: Vec<Command>, log: &Log, cancel: &AtomicBool) -> Result<(), Failure> {
    let dir = own_dir(root, version);
    if let Some(p) = dir.parent() {
        std::fs::create_dir_all(p).map_err(|e| Failure::Failed(e.to_string()))?;
    }
    for c in commands {
        if let Err(e) = logged::run(c, log, cancel) {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                log.push(format!("{}: {e}", dir.display()));
            }
            return Err(e);
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub status: TestStatus,
    pub seconds: f64,
    /// The first line of what failed it.
    pub message: String,
}

/// One environment's run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub tests: HashMap<String, Outcome>,
    /// Where the tests are, for the table: (id, file, 1-based line).
    pub places: Vec<(String, Option<PathBuf>, Option<usize>)>,
    /// Why there are no tests: the last lines of the output.
    pub error: Option<String>,
}

fn message(text: &str) -> String {
    // pytest marks the lines that say what failed with `E`.
    let marked = text.lines().find_map(|l| l.strip_prefix("E ")).map(str::trim).filter(|l| !l.is_empty());
    let line = marked.or_else(|| text.lines().rev().map(str::trim).find(|l| !l.is_empty())).unwrap_or_default();
    line.chars().take(300).collect()
}

/// The tests of `cfg` with the interpreter `python`. Blocks until they end or `cancel` is set.
pub fn run(root: &Path, cfg: &RunConfig, python: &Path, log: &Log, cancel: &AtomicBool) -> Result<Run, Failure> {
    let mut cmd = crate::build(root, cfg, python);
    // The runs must not see each other's `.pyc` files of rewritten tests and last failures.
    cmd.env.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
    if cfg.kind == RunKind::Pytest {
        cmd.args.extend(["-p".into(), "no:cacheprovider".into()]);
    }
    let events = crate::pytest::attach_runner(&mut cmd, cfg.kind).map_err(|e| Failure::Failed(e.to_string()))?;
    let mut feed = TestFeed::new(events);
    logged::run_code(cmd.to_std(), log, cancel)?;
    feed.poll();
    Ok(read(&feed.tree, || {
        let lines = log.lines();
        let last: Vec<String> = lines.iter().rev().filter(|l| !l.trim().is_empty()).take(3).cloned().collect();
        last.into_iter().rev().collect::<Vec<_>>().join("\n")
    }))
}

fn read(tree: &TestTree, output: impl Fn() -> String) -> Run {
    let mut out = Run::default();
    let leaves = tree.nodes.iter().filter(|n| n.is_test || n.status == TestStatus::Error && !n.message.is_empty());
    for n in leaves {
        out.tests.insert(n.id.clone(), Outcome { status: n.status, seconds: n.duration, message: message(&n.message) });
        out.places.push((n.id.clone(), n.file.clone(), n.line));
    }
    if out.tests.is_empty() {
        out.error = Some(output());
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    /// By environment; `None`: the test is not there.
    pub cells: Vec<Option<Outcome>>,
    pub group: Group,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Not the same outcome everywhere.
    Differs,
    FailsEverywhere,
    Same,
}

/// The table: what differs first, then what fails everywhere, then the rest, each in the
/// order of the runs. An environment where nothing ran (`None` or an error) decides nothing.
pub fn table(runs: &[Option<Run>]) -> Vec<Row> {
    let mut order: Vec<String> = Vec::new();
    let mut places: BTreeMap<&str, (Option<PathBuf>, Option<usize>)> = BTreeMap::new();
    for (id, file, line) in runs.iter().flatten().flat_map(|r| &r.places) {
        if !places.contains_key(id.as_str()) {
            order.push(id.clone());
            places.insert(id, (file.clone(), *line));
        }
    }
    let bad = |s: TestStatus| matches!(s, TestStatus::Failed | TestStatus::Error);
    let mut rows: Vec<Row> = order
        .into_iter()
        .map(|id| {
            let ran = |r: &&Option<Run>| r.as_ref().is_some_and(|r| r.error.is_none());
            let cells: Vec<Option<Outcome>> = runs.iter().map(|r| r.as_ref()?.tests.get(&id).cloned()).collect();
            let kinds: BTreeSet<Option<u8>> = runs
                .iter()
                .zip(&cells)
                .filter(|(r, _)| ran(r))
                .map(|(_, c)| c.as_ref().map(|c| if bad(c.status) { 0 } else { u8::from(c.status == TestStatus::Skipped) + 1 }))
                .collect();
            let group = match kinds.len() {
                1 if kinds.contains(&Some(0)) => Group::FailsEverywhere,
                0 | 1 => Group::Same,
                _ => Group::Differs,
            };
            let (file, line) = places.get(id.as_str()).cloned().unwrap_or_default();
            Row { id, file, line, cells, group }
        })
        .collect();
    rows.sort_by_key(|r| r.group);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_tox_environments() {
        assert_eq!(expand("py{310,311}-{a,b}, lint"), ["py310-a", "py310-b", "py311-a", "py311-b", "lint"]);
        assert_eq!(expand("\npy312  # the newest\npy313\n"), ["py312", "py313"]);
        assert_eq!(expand("py{310"), ["py310"]);
        assert!(expand("").is_empty());
        assert!(expand(&"{a,b,c,d,e,f,g,h}".repeat(40)).len() <= 200);
        assert_eq!([version_of("py312-x"), version_of("lint"), version_of("3.9"), version_of("tests-3-12"), version_of("py3")], [Some("3.12".into()), None, Some("3.9".into()), None, None]);
    }

    #[test]
    fn tox_configurations() {
        let root = std::env::temp_dir().join(format!("litebrisk-tox-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("tox.ini"), "[tox]\nmin_version = 4\nenvlist =\n    py{311,312}\n    lint\n[testenv]\ndeps = pytest\n").unwrap();
        assert_eq!(tox_envs(&root), ["py311", "py312"]);
        std::fs::remove_file(root.join("tox.ini")).unwrap();
        std::fs::write(root.join("pyproject.toml"), "[project]\nname = 'x'\n[tool.tox]\nenv_list = [\"3.13\", 'py314-a']\n[tool.other]\nenv_list = ['py39']\n").unwrap();
        assert_eq!(tox_envs(&root), ["3.13", "py314-a"]);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(tox_envs(&root).is_empty());
    }

    fn ran(tests: &[(&str, TestStatus)]) -> Option<Run> {
        let of = |s: TestStatus| Outcome { status: s, seconds: 0.1, message: String::new() };
        Some(Run { tests: tests.iter().map(|(n, s)| (n.to_string(), of(*s))).collect(), places: tests.iter().map(|(n, _)| (n.to_string(), None, Some(3))).collect(), error: None })
    }

    #[test]
    fn what_differs_comes_first() {
        use TestStatus::*;
        let runs = [
            ran(&[("a", Passed), ("b", Failed), ("c", Passed), ("d", Passed), ("e", Skipped)]),
            None,
            ran(&[("a", Passed), ("b", Error), ("c", Failed), ("e", Skipped)]),
            Some(Run { error: Some("no Python".into()), ..Default::default() }),
        ];
        let t = table(&runs);
        let shown: Vec<(&str, Group)> = t.iter().map(|r| (r.id.as_str(), r.group)).collect();
        assert_eq!(shown, [("c", Group::Differs), ("d", Group::Differs), ("b", Group::FailsEverywhere), ("a", Group::Same), ("e", Group::Same)]);
        assert_eq!((t[1].cells.len(), t[1].cells[2].is_none(), t[0].line), (4, true, Some(3)));
        assert!(table(&[]).is_empty());
    }

    #[test]
    fn the_line_that_says_what_failed() {
        assert_eq!(message("def test():\n>   assert 1 == 2\nE   assert 1 == 2\n\nt.py:3: AssertionError"), "assert 1 == 2");
        assert_eq!(message("ValueError: é\n\n"), "ValueError: é");
        assert_eq!(message(""), "");
    }

    #[test]
    fn commands_that_make_an_environment() {
        let root = std::env::temp_dir().join(format!("litebrisk-make-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("requirements.txt"), "requests\n").unwrap();
        let shown = |c: Vec<Command>| c.iter().map(logged::command_line).collect::<Vec<_>>();
        let uv = shown(make_commands(&root, "3.13", None, Some(Path::new("uv"))).unwrap());
        assert!(uv[0].starts_with("uv venv --clear --python 3.13 ") && uv[1].contains("requirements.txt") && uv[1].ends_with(" pytest"), "{uv:?}");
        let venv = shown(make_commands(&root, "3.13", Some(Path::new("python")), None).unwrap());
        assert!(venv[0].starts_with("python -m venv --clear ") && venv[1].contains("-m pip install -r "), "{venv:?}");
        assert!(make_commands(&root, "3.13", None, None).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_real_run_of_every_python_with_pytest() {
        let root = std::env::temp_dir().join(format!("litebrisk matrix é {}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("test_v.py"), "import sys\ndef test_same():\n    pass\ndef test_new():\n    assert sys.version_info >= (3, 14)\n").unwrap();
        let ready: Vec<Env> = find(&root, RunKind::Pytest).envs.into_iter().filter(|e| e.ready).collect();
        if ready.is_empty() {
            platform::skip_test("pytest", "a_real_run_of_every_python_with_pytest");
        }
        let cfg = RunConfig { kind: RunKind::Pytest, name: "t".into(), working_directory: root.to_string_lossy().into_owned(), ..Default::default() };
        let mut runs = Vec::new();
        for e in &ready {
            let r = run(&root, &cfg, &e.python, &Log::default(), &AtomicBool::new(false)).unwrap();
            assert_eq!((r.tests.len(), r.error.clone()), (2, None), "{e:?} {r:?}");
            let new = e.version.split('.').nth(1).unwrap().parse::<u32>().unwrap() >= 14;
            assert_eq!(r.tests["test_v.py::test_new"].status == TestStatus::Passed, new, "{e:?}");
            runs.push(Some(r));
        }
        let versions: BTreeSet<bool> = ready.iter().map(|e| e.version == "3.14").collect();
        if versions.len() == 2 {
            assert_eq!(table(&runs)[0].id, "test_v.py::test_new");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
