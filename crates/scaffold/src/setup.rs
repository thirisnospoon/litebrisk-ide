//! Setting up a project that came without an environment (a clone, an unpacked archive): what
//! to do is read from its files and from the tools on this machine, shown as a plan, and done
//! step by step with the whole output kept. No UI here: the offer and the dialog are
//! `workspace/project_setup_ui.rs`.

use i18n::{tr, trf};
use platform::python::Layout;
use run::env::conda::{self, Conda};
use run::env::logged::{self, Failure, Log};
use run::env::{manager, packages, venv, version::Version, versions};
use run::pyproj::{self, Manager};
use run::{InterpKind, Interpreter, RunConfig, RunFile, RunKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a step does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `base -m venv dir`.
    Venv { base: PathBuf, dir: PathBuf },
    /// `uv venv dir`: uv finds or downloads a Python.
    UvVenv { uv: PathBuf, dir: PathBuf },
    /// A conda environment with this Python (the newest when `None`).
    Conda { conda: Conda, dir: PathBuf, python: Option<String> },
    /// The environment an `environment.yml` describes.
    CondaFile { conda: Conda, dir: PathBuf, file: PathBuf },
    /// `uv sync` / `poetry install`: the environment and the dependencies in one.
    Sync(Manager, PathBuf),
    /// `pipenv sync` / `pipenv install`, with the environment in the project.
    Pipenv(PathBuf),
    /// `pip install -r …`.
    Requirements(Vec<PathBuf>),
    /// `pip install <specs>`.
    Packages(Vec<String>),
    /// `pip install -e .[extras]`.
    Project(Vec<String>),
    /// Run configurations: nothing runs, the caller adds them.
    Runs(Vec<RunConfig>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub title: String,
    pub action: Action,
}

impl Step {
    /// The step makes the environment the later ones install into.
    fn makes_environment(&self) -> bool {
        matches!(
            self.action,
            Action::Venv { .. } | Action::UvVenv { .. } | Action::Conda { .. } | Action::CondaFile { .. } | Action::Sync(..) | Action::Pipenv(_)
        )
    }

    fn needs_environment(&self) -> bool {
        matches!(self.action, Action::Requirements(_) | Action::Packages(_) | Action::Project(_))
    }
}

/// What will be done, in order, and what the user should know about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub notes: Vec<String>,
}

impl Plan {
    /// Worth offering unasked: an environment to make for a project that says what it needs.
    /// A folder with a few scripts is left alone.
    pub fn worth_offering(&self) -> bool {
        self.steps.iter().any(Step::makes_environment)
            && self.steps.iter().any(|s| match &s.action {
                Action::Runs(v) => v.iter().any(|c| c.kind == RunKind::Django),
                Action::Venv { .. } | Action::UvVenv { .. } | Action::Conda { .. } => false,
                _ => true,
            })
    }
}

/// The tools of this machine a plan can use.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Base interpreters (no virtual environments).
    pub pythons: Vec<Interpreter>,
    pub uv: Option<PathBuf>,
    pub poetry: Option<PathBuf>,
    pub pipenv: Option<PathBuf>,
    pub conda: Option<Conda>,
}

impl Found {
    /// `interpreters`: what discovery found. Only looks for files; nothing is started.
    pub fn look(interpreters: &[Interpreter]) -> Found {
        let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|d| d.is_absolute()).collect()).unwrap_or_default();
        let pipenv = Layout::host().program_names("pipenv");
        Found {
            pythons: interpreters.iter().filter(|i| i.kind != InterpKind::Venv).cloned().collect(),
            uv: pyproj::find_tool(Manager::Uv, None),
            poetry: pyproj::find_tool(Manager::Poetry, None),
            pipenv: dirs.iter().flat_map(|d| pipenv.iter().map(|n| d.join(n))).find(|p| p.is_file()),
            conda: Conda::find(None),
        }
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The plan for the project at `root`. `current`: the environment it already has, to install
/// into; `runs`: its run configurations.
pub fn plan(root: &Path, found: &Found, current: Option<&Path>, runs: &RunFile) -> Plan {
    let mut plan = Plan::default();
    let pyproject = read(&root.join("pyproject.toml"));
    let manager = pyproj::detect(root);
    let tool = manager.and_then(|m| Some((m, if m == Manager::Uv { found.uv.clone() } else { found.poetry.clone() }?)));
    let file = conda::environment_file(root);
    if let Some((m, tool)) = tool {
        let title = trf("Create the environment and install the dependencies: {command}", &[("command", if m == Manager::Uv { "uv sync" } else { "poetry install" })]);
        plan.steps.push(Step { title, action: Action::Sync(m, tool) });
    } else if let (Some(file), Some(conda), None) = (&file, &found.conda, current) {
        plan.steps.push(conda_file_step(conda, &root.join(conda::FOLDER), file.clone()));
    } else if let (true, Some(pipenv)) = (root.join("Pipfile").is_file(), &found.pipenv) {
        let title = trf("Create the environment and install the dependencies: {command}", &[("command", pipenv_args(root).join(" ").as_str())]);
        plan.steps.push(Step { title, action: Action::Pipenv(pipenv.clone()) });
    } else {
        if let Some(m) = manager {
            plan.notes.push(trf(
                "{tool} is not installed: pip installs the dependencies, without the exact versions of {lock}",
                &[("tool", m.name()), ("lock", m.lock_file())],
            ));
        }
        if file.is_some() && current.is_none() {
            plan.notes.push(tr("environment.yml needs conda, mamba or micromamba, which was not found: it is not used").to_string());
        }
        if current.is_none() {
            environment_step(root, found, &pyproject, &mut plan);
        }
        if current.is_some() || !plan.steps.is_empty() {
            install_steps(root, &pyproject, &mut plan);
        }
    }
    let configs = detect_runs(root, runs);
    if !configs.is_empty() {
        let names = configs.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
        plan.steps.push(Step { title: trf("Add run configurations: {names}", &[("names", &names)]), action: Action::Runs(configs) });
    }
    plan
}

/// The conda environment `environment.yml` names is on this machine already, or one is in the
/// project: the user made it, and choosing it is all there is to do.
pub fn has_environment(root: &Path, interpreters: &[Interpreter]) -> bool {
    let text = conda::environment_file(root).map(|f| read(&f)).unwrap_or_default();
    let name = text.lines().find_map(|l| l.strip_prefix("name:")).map(|n| n.trim().trim_matches(['"', '\'']));
    let named = |i: &Interpreter| conda::prefix(&i.path).and_then(Path::file_name).is_some_and(|f| Some(f.to_string_lossy().as_ref()) == name);
    root.join(conda::FOLDER).join("conda-meta").is_dir() || interpreters.iter().any(named)
}

/// The environments `conda` can make for the project, for Add Interpreter: the one its
/// `environment.yml` describes, then one for each of the usual Pythons.
pub fn conda_steps(root: &Path, conda: &Conda) -> Vec<Step> {
    let dir = root.join(conda::FOLDER);
    if dir.exists() {
        return Vec::new();
    }
    let file = conda::environment_file(root).map(|file| conda_file_step(conda, &dir, file));
    let new = |python: Option<&str>| {
        let what = python.map_or(tr("the newest Python").to_string(), |v| format!("Python {v}"));
        let title = trf("New {dir} with {python} ({tool})", &[("dir", conda::FOLDER), ("python", &what), ("tool", conda.kind.name())]);
        Step { title, action: Action::Conda { conda: conda.clone(), dir: dir.clone(), python: python.map(str::to_string) } }
    };
    file.into_iter().chain([None, Some("3.13"), Some("3.12"), Some("3.11"), Some("3.10")].map(new)).collect()
}

fn conda_file_step(conda: &Conda, dir: &Path, file: PathBuf) -> Step {
    let title = trf("Create a conda environment in {dir} from {file}", &[("dir", conda::FOLDER), ("file", &name_of(&file))]);
    Step { title, action: Action::CondaFile { conda: conda.clone(), dir: dir.to_path_buf(), file } }
}

fn environment_step(root: &Path, found: &Found, pyproject: &str, plan: &mut Plan) {
    let Some(dir) = venv::free_dir(root) else {
        plan.notes.push(tr("The project already has .venv and venv").to_string());
        return;
    };
    let pinned = read(&root.join(".python-version"));
    let pinned = pinned.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'));
    let spec = versions::requires_python(pyproject);
    let step = match base_python(&found.pythons, spec.as_ref(), pinned) {
        Some(base) => Step {
            title: trf("Create {dir} with Python {version}", &[("dir", &name_of(&dir)), ("version", &base.version)]),
            action: Action::Venv { base: base.path.clone(), dir },
        },
        None => match &found.uv {
            Some(uv) => Step {
                title: trf("Create {dir} with uv, which downloads Python if it has to", &[("dir", &name_of(&dir))]),
                action: Action::UvVenv { uv: uv.clone(), dir },
            },
            None => {
                plan.notes.push(match found.pythons.is_empty() {
                    true => tr("No Python was found: install it from python.org").to_string(),
                    false => tr("None of the installed Pythons is a version the project allows").to_string(),
                });
                return;
            }
        },
    };
    plan.steps.push(step);
}

/// The interpreter for a new environment: the version `.python-version` pins, else the newest
/// the project allows; one that is not conda's before one that is.
fn base_python<'a>(pythons: &'a [Interpreter], spec: Option<&run::env::version::Spec>, pinned: Option<&str>) -> Option<&'a Interpreter> {
    let mut fit: Vec<(&Interpreter, Version)> =
        pythons.iter().filter_map(|i| Some((i, Version::parse(&i.version)?))).filter(|(_, v)| spec.is_none_or(|s| s.admits(v))).collect();
    fit.sort_by(|(a, x), (b, y)| (a.kind == InterpKind::Conda).cmp(&(b.kind == InterpKind::Conda)).then(y.cmp(x)));
    // `3.1` is not a start of `3.12`.
    let exact = |i: &Interpreter, p: &str| i.version == p || i.version.strip_prefix(p).is_some_and(|r| r.starts_with('.'));
    let minor = |p: &str| p.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
    let pinned = pinned.and_then(|p| fit.iter().find(|(i, _)| exact(i, p)).or_else(|| fit.iter().find(|(i, _)| exact(i, &minor(p)))));
    pinned.or(fit.first()).map(|(i, _)| *i)
}

/// Whether a requirements file asks for anything (one that is not UTF-8 is pip's to read).
fn asks(path: &Path) -> bool {
    match std::fs::read_to_string(path) {
        Ok(t) => t.lines().map(str::trim).any(|l| !l.is_empty() && !l.starts_with('#')),
        Err(_) => path.is_file(),
    }
}

fn requirement_files(root: &Path) -> Vec<PathBuf> {
    let first = |names: &[&str]| names.iter().map(|n| root.join(n)).find(|p| asks(p));
    let main = first(&["requirements.txt", "requirements/dev.txt", "requirements/local.txt", "requirements/base.txt"]);
    let dev = first(&["requirements-dev.txt", "requirements_dev.txt", "dev-requirements.txt"]);
    main.into_iter().chain(dev).collect()
}

fn install_steps(root: &Path, pyproject: &str, plan: &mut Plan) {
    let files = requirement_files(root);
    if !files.is_empty() {
        let names: Vec<String> = files.iter().map(|f| run::relativize(root, f).replace('\\', "/")).collect();
        plan.steps.push(Step { title: trf("Install the packages of {files}", &[("files", &names.join(", "))]), action: Action::Requirements(files) });
        return;
    }
    let pipfile = root.join("Pipfile");
    if pipfile.is_file() {
        let (specs, skipped) = versions::pipfile(&read(&pipfile));
        plan.notes.push(tr("Pipenv is not installed: pip installs the packages of the Pipfile, without the exact versions of its lock file").to_string());
        if !skipped.is_empty() {
            plan.notes.push(trf("Not installed, they come from Git or a folder: {packages}", &[("packages", &skipped.join(", "))]));
        }
        if !specs.is_empty() {
            plan.steps.push(Step { title: trf("Install the packages of {files}", &[("files", "Pipfile")]), action: Action::Packages(specs) });
        }
        return;
    }
    let builds = pyproject.lines().any(|l| l.trim() == "[build-system]") || root.join("setup.py").is_file() || root.join("setup.cfg").is_file();
    if builds {
        let extras = dev_extras(pyproject);
        let what = if extras.is_empty() { ".".to_string() } else { format!(".[{}]", extras.join(",")) };
        plan.steps.push(Step { title: trf("Install the project and its dependencies: {command}", &[("command", &format!("pip install -e {what}"))]), action: Action::Project(extras) });
        return;
    }
    let deps = venv::pyproject_dependencies(pyproject);
    if !deps.is_empty() {
        plan.steps.push(Step { title: trf("Install the packages of {files}", &[("files", "pyproject.toml")]), action: Action::Packages(deps) });
    }
}

/// The optional dependencies a developer of the project wants.
fn dev_extras(pyproject: &str) -> Vec<String> {
    let mut section = "";
    let mut out = Vec::new();
    for line in pyproject.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') && !line.contains(['"', '\'']) {
            section = line.trim_matches(['[', ']']).trim();
        } else if section == "project.optional-dependencies" {
            let key = line.split_once('=').map_or("", |(k, _)| k.trim());
            if matches!(key, "dev" | "test" | "tests" | "testing") {
                out.push(key.to_string());
            }
        }
    }
    out
}

fn pipenv_args(root: &Path) -> Vec<&'static str> {
    vec!["pipenv", if root.join("Pipfile.lock").is_file() { "sync" } else { "install" }, "--dev"]
}

// --- Run configurations ---------------------------------------------------------------------

fn has_main_block(src: &str) -> bool {
    src.lines().any(|l| l.strip_prefix("if").is_some_and(|r| r.contains("__name__") && r.contains("__main__")))
}

/// Python files directly in `dir`, by name.
fn python_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "py") && p.is_file()).collect();
    v.sort();
    v
}

fn is_test_file(p: &Path) -> bool {
    let n = name_of(p);
    n.ends_with(".py") && (n.starts_with("test_") || n.ends_with("_test.py"))
}

/// Scripts of the project's root worth a configuration each.
const MAX_SCRIPTS: usize = 3;

/// What can be run in the project and has no configuration yet: Django's server and tests, a
/// FastAPI or Flask application, scripts and packages with a `__main__`, the tests.
pub fn detect_runs(root: &Path, existing: &RunFile) -> Vec<RunConfig> {
    let mut out: Vec<RunConfig> = Vec::new();
    let manage = run::django::find_manage(root).map(|(m, _)| m);
    if let Some(m) = &manage {
        out.push(RunConfig::for_django(root, RunKind::Django, m, false));
        out.push(RunConfig::for_django(root, RunKind::DjangoTests, m, false));
    }
    let app = if manage.is_none() { run::web::find_app(root, None) } else { None };
    let app_file = app.as_ref().map(|(_, file, _)| file.clone());
    out.extend(app.map(|(kind, file, target)| RunConfig::for_web(kind, &file, target)));

    let mut scripts: Vec<PathBuf> = python_files(root)
        .into_iter()
        .filter(|p| !matches!(name_of(p).as_str(), "manage.py" | "setup.py" | "conftest.py" | "noxfile.py") && !is_test_file(p) && Some(p) != app_file.as_ref())
        .filter(|p| name_of(p) == "main.py" || has_main_block(&read(p)))
        .collect();
    scripts.sort_by_key(|p| name_of(p) != "main.py");
    out.extend(scripts.iter().take(MAX_SCRIPTS).map(|p| RunConfig::for_file(root, p)));
    for dir in [root.to_path_buf(), root.join("src")] {
        let mut packages: Vec<PathBuf> =
            std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("__main__.py").is_file() && p.join("__init__.py").is_file()).collect();
        packages.sort();
        out.extend(packages.iter().map(|p| RunConfig { name: name_of(p), module: true, target: name_of(p), ..Default::default() }));
    }
    out.extend(tests(root, manage.is_some()));

    let mut names: Vec<String> = existing.configurations.iter().map(|c| c.name.clone()).collect();
    out.retain(|c| !existing.configurations.iter().any(|e| e.kind == c.kind && e.target == c.target && e.module == c.module));
    for c in &mut out {
        c.temporary = false;
        let base = c.name.clone();
        let mut n = 2;
        while names.contains(&c.name) {
            c.name = format!("{base} ({n})");
            n += 1;
        }
        names.push(c.name.clone());
    }
    out
}

/// The project's tests, with pytest when anything says so. Django runs its own.
fn tests(root: &Path, django: bool) -> Option<RunConfig> {
    let pyproject = read(&root.join("pyproject.toml"));
    let configured = root.join("pytest.ini").is_file() || pyproject.contains("[tool.pytest") || root.join("conftest.py").is_file();
    if django && !configured {
        return None;
    }
    let folder = ["tests", "test"].iter().map(|n| root.join(n)).find(|d| d.is_dir());
    let files = |d: &Path| python_files(d).into_iter().filter(|p| is_test_file(p)).collect::<Vec<_>>();
    // Test files can lie one folder deeper (`tests/unit/test_x.py`).
    let in_folder = folder.iter().flat_map(|d| {
        let below = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
        std::iter::once(d.clone()).chain(below).collect::<Vec<_>>()
    });
    let found: Vec<PathBuf> = in_folder.flat_map(|d| files(&d)).collect();
    let (target, found) = match (folder, found.is_empty()) {
        (Some(d), false) => (Some(d), found),
        _ => (None, files(root)),
    };
    if found.is_empty() {
        return None;
    }
    let named = |f: &str| read(&root.join(f)).to_lowercase().contains("pytest");
    let unittest = !configured
        && !target.as_ref().is_some_and(|d| d.join("conftest.py").is_file())
        && !["pyproject.toml", "requirements.txt", "requirements-dev.txt", "setup.cfg", "tox.ini", "Pipfile", "environment.yml"].iter().any(|f| named(f))
        && found.iter().take(20).map(|p| read(p)).all(|t| t.contains("unittest") && !t.contains("import pytest"));
    let kind = if unittest { RunKind::Unittest } else { RunKind::Pytest };
    // pytest without a target runs what the project's own settings name.
    let target = match target {
        Some(d) if unittest || !configured => run::relativize(root, &d),
        _ => String::new(),
    };
    Some(RunConfig { name: tr("Tests").to_string(), kind, target, ..Default::default() })
}

// --- Doing it -------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Running,
    Done,
    /// With the line that says what went wrong.
    Failed(String),
    /// It needed the environment, which was not made, or the work was cancelled before it.
    Skipped,
}

/// Does the steps that are not done yet, telling `on` how each goes. A failed step does not
/// stop those that can still be done: without its environment nothing is installed, but the
/// run configurations are added. Returns the project's interpreter. Blocks.
pub fn execute(root: &Path, steps: &[Step], states: &[State], current: Option<PathBuf>, log: &Log, cancel: &AtomicBool, on: impl Fn(usize, State)) -> Option<PathBuf> {
    let mut python = current;
    for (i, step) in steps.iter().enumerate().filter(|(i, _)| states.get(*i) != Some(&State::Done)) {
        if cancel.load(Ordering::Relaxed) || step.needs_environment() && python.is_none() {
            on(i, State::Skipped);
            continue;
        }
        on(i, State::Running);
        let done = run_step(root, step, &mut python, log, cancel);
        on(
            i,
            match done {
                Ok(()) => State::Done,
                Err(Failure::Cancelled) => State::Failed(tr("Cancelled").to_string()),
                Err(Failure::Failed(e)) => State::Failed(e),
            },
        );
    }
    python
}

fn command(exe: &Path, root: &Path) -> Command {
    let mut c = Command::new(exe);
    c.current_dir(root)
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
        .env("PIP_NO_INPUT", "1")
        .env("PIP_PROGRESS_BAR", "off")
        // The project's environment, not one activated where the IDE was started.
        .env_remove("VIRTUAL_ENV")
        .env_remove("CONDA_PREFIX");
    run::env::pip_offline(&mut c);
    c
}

/// `pip install …` into the environment of `python`, through uv when it has no pip.
fn pip(python: &Path, root: &Path) -> Command {
    match packages::tool_for(python) {
        packages::Tool::Uv(uv) => {
            let mut c = command(&uv, root);
            c.args(["pip", "install", "--python"]).arg(python);
            c
        }
        _ => {
            let mut c = command(python, root);
            c.args(["-m", "pip", "install"]);
            c
        }
    }
}

fn no_python() -> Failure {
    Failure::Failed(tr("The new environment has no Python").to_string())
}

fn run_step(root: &Path, step: &Step, python: &mut Option<PathBuf>, log: &Log, cancel: &AtomicBool) -> Result<(), Failure> {
    let run = |c: Command| logged::run(c, log, cancel);
    // A half-made environment would be taken for a working one at the next start.
    let make = |c: Command, dir: &Path| {
        let new = !dir.exists();
        run(c).inspect_err(|_| {
            if new {
                if let Err(e) = std::fs::remove_dir_all(dir).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) {
                    log.push(format!("{}: {e}", dir.display()));
                }
            }
        })
    };
    match &step.action {
        Action::Venv { base, dir } => {
            let mut c = command(base, root);
            c.args(["-m", "venv"]).arg(dir);
            make(c, dir)?;
            *python = Some(run::venv_python(dir).ok_or_else(no_python)?);
        }
        Action::UvVenv { uv, dir } => {
            let mut c = command(uv, root);
            // With pip: `pip install` in the terminal then goes into this environment.
            c.args(["venv", "--seed"]).arg(dir);
            make(c, dir)?;
            *python = Some(run::venv_python(dir).ok_or_else(no_python)?);
        }
        Action::Conda { conda, dir, python: version } => {
            make(conda.create(dir, version.as_deref()), dir)?;
            *python = Some(conda_python(dir, log)?);
        }
        Action::CondaFile { conda, dir, file } => {
            make(conda.create_from(dir, file), dir)?;
            *python = Some(conda_python(dir, log)?);
        }
        Action::Sync(m, tool) => {
            let args = |a: Vec<String>| {
                let mut c = command(tool, root);
                c.args(a);
                if *m == Manager::Poetry {
                    c.arg("--no-interaction");
                }
                c
            };
            if *m == Manager::Poetry && pyproj::lock_outdated(root, *m) {
                run(args(m.lock_args()))?;
            }
            run(args(m.sync_args()))?;
            *python = Some(manager::environment_python(*m, tool, root).ok_or_else(no_python)?);
        }
        Action::Pipenv(tool) => {
            let mut c = command(tool, root);
            c.args(&pipenv_args(root)[1..]).envs([("PIPENV_VENV_IN_PROJECT", "1"), ("PIPENV_YES", "1"), ("PIPENV_NOSPIN", "1")]);
            run(c)?;
            *python = Some(run::venv_python(&root.join(".venv")).ok_or_else(no_python)?);
        }
        Action::Requirements(files) => {
            let Some(python) = python.as_deref() else { return Err(no_python()) };
            let mut c = pip(python, root);
            for f in files {
                c.arg("-r").arg(f);
            }
            run(c)?;
        }
        Action::Packages(specs) => {
            let Some(python) = python.as_deref() else { return Err(no_python()) };
            let mut c = pip(python, root);
            // A spec is the project's text: one that begins with a dash is no option.
            c.arg("--").args(specs);
            run(c)?;
        }
        Action::Project(extras) => {
            let Some(python) = python.as_deref() else { return Err(no_python()) };
            let mut c = pip(python, root);
            c.arg("-e").arg(if extras.is_empty() { ".".to_string() } else { format!(".[{}]", extras.join(",")) });
            run(c)?;
        }
        Action::Runs(_) => {}
    }
    Ok(())
}

fn conda_python(dir: &Path, log: &Log) -> Result<PathBuf, Failure> {
    let python = conda::interpreter(dir).ok_or_else(no_python)?.path;
    if let Err(e) = conda::ignore_in_git(dir) {
        log.push(format!("{}: {e}", dir.display()));
    }
    Ok(python)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    /// Tests of one process run at the same time.
    static DIRS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl Dir {
        fn new(tag: &str, files: &[(&str, &str)]) -> Dir {
            let n = DIRS.fetch_add(1, Ordering::Relaxed);
            let d = std::env::temp_dir().join(format!("litebrisk-setup-{tag}-{}-{n} проєкт 1", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            for (name, text) in files {
                let p = d.join(name);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            Dir(d)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn python(version: &str, kind: InterpKind) -> Interpreter {
        Interpreter { path: PathBuf::from(format!("py{version}{kind:?}")), version: version.into(), kind }
    }

    fn system() -> Found {
        Found { pythons: vec![python("3.11.9", InterpKind::System), python("3.13.1", InterpKind::System)], ..Default::default() }
    }

    fn actions(p: &Plan) -> Vec<&'static str> {
        p.steps
            .iter()
            .map(|s| match &s.action {
                Action::Venv { .. } => "venv",
                Action::UvVenv { .. } => "uv venv",
                Action::Conda { .. } => "conda",
                Action::CondaFile { .. } => "conda file",
                Action::Sync(Manager::Uv, _) => "uv sync",
                Action::Sync(Manager::Poetry, _) => "poetry install",
                Action::Pipenv(_) => "pipenv",
                Action::Requirements(_) => "requirements",
                Action::Packages(_) => "packages",
                Action::Project(_) => "project",
                Action::Runs(_) => "runs",
            })
            .collect()
    }

    fn plan_of(files: &[(&str, &str)], found: &Found) -> Plan {
        let d = Dir::new("plan", files);
        plan(&d.0, found, None, &RunFile::default())
    }

    #[test]
    fn the_right_tool() {
        let conda = Some(Conda { exe: "conda".into(), kind: conda::Kind::Conda });
        let all = Found { uv: Some("uv".into()), poetry: Some("poetry".into()), pipenv: Some("pipenv".into()), conda, ..system() };
        let plain = system();
        for (files, with_tools, without) in [
            (&[("uv.lock", ""), ("pyproject.toml", "[project]\ndependencies = ['rich']\n")][..], &["uv sync"][..], &["venv", "packages"][..]),
            (&[("poetry.lock", ""), ("pyproject.toml", "[build-system]\n[tool.poetry]\n")], &["poetry install"], &["venv", "project"]),
            (&[("requirements.txt", "rich\n")], &["venv", "requirements"], &["venv", "requirements"]),
            (&[("Pipfile", "[packages]\nrich = '*'\n")], &["pipenv"], &["venv", "packages"]),
            (&[("environment.yml", "name: x\n")], &["conda file"], &["venv"]),
            (&[("environment.yml", "name: x\n"), ("requirements.txt", "rich")], &["conda file"], &["venv", "requirements"]),
            (&[("setup.py", "")], &["venv", "project"], &["venv", "project"]),
            (&[("requirements.txt", "# nothing\n\n")], &["venv"], &["venv"]),
        ] {
            assert_eq!(actions(&plan_of(files, &all)), with_tools, "{files:?}");
            assert_eq!(actions(&plan_of(files, &plain)), without, "{files:?}");
        }
        assert!(plan_of(&[("uv.lock", "")], &plain).notes[0].contains("uv"));
        assert!(plan_of(&[("environment.yml", "")], &plain).notes[0].contains("conda"));
    }

    #[test]
    fn offered_only_for_a_project_that_says_what_it_needs() {
        let offered = |files: &[(&str, &str)]| plan_of(files, &system()).worth_offering();
        assert!(offered(&[("requirements.txt", "rich\n")]));
        assert!(offered(&[("manage.py", "import django\n")]));
        assert!(!offered(&[("main.py", "print()\n")]));
        assert!(!offered(&[]));
        // Nothing to make an environment with.
        let none = plan_of(&[("requirements.txt", "rich\n")], &Found::default());
        assert!(!none.worth_offering() && none.steps.is_empty() && !none.notes.is_empty());
    }

    #[test]
    fn the_python_a_project_asks_for() {
        let base = |pythons: &[Interpreter], spec: &str, pin: Option<&str>| {
            base_python(pythons, run::env::version::Spec::parse(spec, false).as_ref(), pin).map(|i| (i.version.clone(), i.kind))
        };
        use InterpKind::{Conda, System};
        let all = [python("3.9.1", System), python("3.12.4", System), python("3.13.1", System), python("3.14.0", Conda), python("", System)];
        assert_eq!(base(&all, "", None), Some(("3.13.1".into(), System)));
        assert_eq!(base(&all, ">=3.9,<3.13", None), Some(("3.12.4".into(), System)));
        assert_eq!(base(&all, ">=3.14", None), Some(("3.14.0".into(), Conda)));
        assert_eq!(base(&all, ">=3.15", None), None);
        assert_eq!(base(&all, "", Some("3.12")), Some(("3.12.4".into(), System)));
        assert_eq!(base(&all, "", Some("3.12.9")), Some(("3.12.4".into(), System)));
        assert_eq!(base(&all, "", Some("3.1")), Some(("3.13.1".into(), System)));
        assert_eq!(base(&all, "", Some("pypy3.10")), Some(("3.13.1".into(), System)));
    }

    #[test]
    fn an_environment_that_exists_is_filled() {
        let d = Dir::new("current", &[("requirements.txt", "rich\n"), ("requirements-dev.txt", "pytest\n")]);
        let p = plan(&d.0, &system(), Some(Path::new("python")), &RunFile::default());
        assert_eq!(actions(&p), ["requirements"]);
        assert!(p.steps[0].title.contains("requirements.txt, requirements-dev.txt"), "{}", p.steps[0].title);
        assert!(!p.worth_offering());
    }

    #[test]
    fn what_to_run() {
        let names = |files: &[(&str, &str)]| {
            let d = Dir::new("runs", files);
            detect_runs(&d.0, &RunFile::default()).into_iter().map(|c| (c.name, c.kind, c.target)).collect::<Vec<_>>()
        };
        let row = |n: &str, k, t: &str| (n.to_string(), k, t.to_string());
        let guard = "if __name__ == \"__main__\":\n    pass\n";
        assert_eq!(
            names(&[("manage.py", "import django"), ("tests/test_a.py", "")]),
            [row("Django server", RunKind::Django, "manage.py"), row("Django tests", RunKind::DjangoTests, "manage.py")]
        );
        assert_eq!(
            names(&[("app.py", "from flask import Flask\napp = Flask(__name__)\n"), ("tool.py", guard), ("lib.py", "x = 1"), ("test_x.py", "import pytest")]),
            [row("Flask (app)", RunKind::Flask, "app:app"), row("tool", RunKind::Python, "tool.py"), row("Tests", RunKind::Pytest, "")]
        );
        assert_eq!(
            names(&[("src/pkg/__init__.py", ""), ("src/pkg/__main__.py", ""), ("tests/unit/test_x.py", "import unittest\n")]),
            [row("pkg", RunKind::Python, "pkg"), row("Tests", RunKind::Unittest, "tests")]
        );
        assert!(names(&[]).is_empty());

        // What is there already is not added again, and names stay unique.
        let d = Dir::new("existing", &[("main.py", ""), ("run.py", guard)]);
        let have = RunConfig { name: "run".into(), target: "other.py".into(), ..Default::default() };
        let main = RunConfig { name: "x".into(), target: "main.py".into(), ..Default::default() };
        let got = detect_runs(&d.0, &RunFile { configurations: vec![have, main], ..Default::default() });
        assert_eq!(got.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["run (2)"]);
        assert!(!got[0].temporary);
    }

    #[test]
    fn a_failed_step_leaves_the_rest_sensible() {
        let d = Dir::new("fail", &[]);
        let step = |action| Step { title: String::new(), action };
        let steps = [
            step(Action::Venv { base: "litebrisk-no-python".into(), dir: d.0.join(".venv") }),
            step(Action::Packages(vec!["rich".into()])),
            step(Action::Runs(Vec::new())),
        ];
        let states = std::cell::RefCell::new(vec![State::Waiting; 3]);
        let log = Log::default();
        let python = execute(&d.0, &steps, &[], None, &log, &AtomicBool::new(false), |i, s| states.borrow_mut()[i] = s);
        let got = states.borrow().clone();
        assert!(python.is_none() && matches!(got[0], State::Failed(_)), "{got:?}");
        assert_eq!(got[1..], [State::Skipped, State::Done]);
        // Cancelled before anything ran.
        execute(&d.0, &steps, &got, None, &log, &AtomicBool::new(true), |i, s| states.borrow_mut()[i] = s);
        assert_eq!(*states.borrow(), [State::Skipped, State::Skipped, State::Done]);
    }
}
