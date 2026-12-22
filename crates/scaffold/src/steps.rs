//! The steps that turn the options into a project, each one a blocking call (run them off the
//! UI thread, one after another).

use crate::files::{dependencies, dev_dependencies};
use crate::{Options, Packages, Python, Template};
use i18n::{tr, trf};
use run::pyproj::Manager;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Folder,
    Files,
    /// The environment (with uv, also the packages).
    Environment,
    /// pip: the dependencies into the new `.venv`.
    Packages,
    /// `django-admin startproject <package> .`
    Django,
    Git,
    GitHub,
}

impl Step {
    pub fn title(self, o: &Options) -> String {
        let python = o.python.as_ref().and_then(Python::minor).map(|v| format!("Python {v}")).unwrap_or_else(|| "Python".into());
        match self {
            Step::Folder => tr("Create the folder").into(),
            Step::Files => tr("Write the files").into(),
            Step::Environment if o.packages == Packages::Uv && o.template != Template::Empty => {
                trf("Create .venv with {python} and install the packages (uv)", &[("python", &python)])
            }
            Step::Environment => trf("Create .venv with {python}", &[("python", &python)]),
            Step::Packages => trf("Install {packages}", &[("packages", &install_list(o).join(", "))]),
            Step::Django => tr("Create the Django project").into(),
            Step::Git => tr("Create the Git repository").into(),
            Step::GitHub => tr("Create the GitHub repository and push").into(),
        }
    }
}

/// What the options make, in order.
pub fn steps(o: &Options) -> Vec<Step> {
    let mut v = vec![Step::Folder, Step::Files];
    if o.packages != Packages::None && o.python.is_some() {
        v.push(Step::Environment);
        if o.packages == Packages::Venv && !install_list(o).is_empty() {
            v.push(Step::Packages);
        }
        if o.template == Template::Django {
            v.push(Step::Django);
        }
    }
    if o.git {
        v.push(Step::Git);
        if o.github.is_some() {
            v.push(Step::GitHub);
        }
    }
    v
}

/// What pip installs: the project itself when it is a package (its dependencies come with
/// it), else the dependencies; the test tools in both cases.
fn install_list(o: &Options) -> Vec<String> {
    let mut v: Vec<String> = if o.template.packaged() { vec!["-e".into(), ".".into()] } else { dependencies(o).iter().map(|d| d.to_string()).collect() };
    v.extend(dev_dependencies(o.template).iter().map(|d| d.to_string()));
    v
}

/// Runs `step`. `cancel` stops a running tool.
pub fn run_step(step: Step, o: &Options, cancel: &AtomicBool) -> Result<(), String> {
    let dir = o.dir();
    match step {
        Step::Folder => {
            std::fs::create_dir_all(&dir).map_err(|e| trf("Cannot create {path}: {e}", &[("path", &dir.display().to_string()), ("e", &e.to_string())]))?;
            // A folder Litebrisk IDE just made holds nothing to distrust; without the record
            // the project only asks once more.
            let _ = platform::trust::trust(&dir);
            Ok(())
        }
        Step::Files => {
            for (rel, text) in crate::files(o) {
                let path = dir.join(&rel);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                }
                std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            if let Some(f) = crate::run_file(o) {
                run::save(&dir, &f).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        Step::Environment => environment(o, &dir, cancel),
        Step::Packages => {
            let python = venv_python(&dir)?;
            let mut c = tool(&python, &dir);
            c.args(["-m", "pip", "install", "--disable-pip-version-check"]).args(install_list(o));
            run::env::pip_offline(&mut c);
            run_tool(c, cancel)
        }
        Step::Django => {
            let python = venv_python(&dir)?;
            let mut c = tool(&python, &dir);
            c.args(["-m", "django", "startproject", &o.package(), "."]);
            run_tool(c, cancel)
        }
        Step::Git => git::Repo::init(&dir).map(drop).map_err(|e| e.0),
        Step::GitHub => {
            let repo = git::Repo::discover(&dir).ok_or_else(|| tr("The Git repository is missing").to_string())?;
            repo.commit_all("Initial commit").map_err(|e| e.0)?;
            let gh = git::github::Gh::find(&dir).ok_or_else(|| git::github::NO_GH.to_string())?;
            gh.repo_create(&o.dist(), o.github.unwrap_or(true)).map(drop)
        }
    }
}

fn environment(o: &Options, dir: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let Some(python) = &o.python else { return Ok(()) };
    match o.packages {
        Packages::None => Ok(()),
        Packages::Venv => {
            let Python::Installed { path, .. } = python else { return Err(tr("Choose an installed Python for pip + venv").into()) };
            let mut c = tool(path, dir);
            c.args(["-m", "venv", ".venv"]);
            run_tool(c, cancel)
        }
        Packages::Uv => {
            let uv = run::pyproj::find_tool(Manager::Uv, None).ok_or_else(|| tr("uv is not installed").to_string())?;
            let spec = match python {
                Python::Installed { path, .. } => path.display().to_string(),
                Python::Uv(v) => v.clone(),
            };
            let mut c = tool(&uv, dir);
            if dir.join("pyproject.toml").is_file() {
                c.args(["sync", "--python", &spec]);
            } else {
                c.args(["venv", "--python", &spec, ".venv"]);
            }
            run_tool(c, cancel)
        }
    }
}

fn venv_python(dir: &Path) -> Result<PathBuf, String> {
    run::venv_python(&dir.join(".venv")).ok_or_else(|| tr("The new environment has no Python").to_string())
}

fn tool(exe: &Path, dir: &Path) -> Command {
    let mut c = Command::new(exe);
    c.current_dir(dir)
        .env("PYTHONIOENCODING", "utf-8")
        .env("NO_COLOR", "1")
        // The new project's environment, not one activated where the IDE was started.
        .env_remove("VIRTUAL_ENV")
        .env_remove("CONDA_PREFIX")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::process::no_window(&mut c);
    c
}

/// Runs `c` to the end, or kills it when `cancel` is set. The error is the output line
/// that says what went wrong.
fn run_tool(mut c: Command, cancel: &AtomicBool) -> Result<(), String> {
    let mut child = c.spawn().map_err(|e| format!("{:?}: {e}", c.get_program()))?;
    // Both pipes are drained on their own threads, so a chatty tool never blocks on a full pipe.
    let drain = |p: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut p) = p {
                let mut buf = Vec::new();
                let _ = p.read_to_end(&mut buf);
                s = String::from_utf8_lossy(&buf).into_owned();
            }
            s
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr("Cancelled").into());
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if status.success() {
        Ok(())
    } else {
        Err(error_line(&err, &out))
    }
}

/// The line that says what went wrong: the last one mentioning an error, else the last one.
pub(crate) fn error_line(stderr: &str, stdout: &str) -> String {
    let pick = |t: &str| {
        let lines: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        lines.iter().rev().find(|l| l.to_lowercase().contains("error")).or(lines.last()).map(|l| l.to_string())
    };
    pick(stderr).or_else(|| pick(stdout)).unwrap_or_else(|| tr("failed").into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHub {
    /// gh is not installed.
    Missing,
    /// gh is installed but not signed in.
    SignedOut,
    Ready,
}

/// What New Project can use on this machine.
#[derive(Clone, Debug)]
pub struct Tools {
    /// Interpreters to create an environment from (no virtualenvs), newest first.
    pub pythons: Vec<run::Interpreter>,
    pub uv: bool,
    /// The versions uv can use, as "3.13", newest first.
    pub uv_pythons: Vec<String>,
    pub git: bool,
    pub github: GitHub,
}

/// Looks for Python, uv, git and gh. Blocks for a few seconds at most.
pub fn probe(root: &Path) -> Tools {
    let mut pythons: Vec<run::Interpreter> = run::discover_all(root).into_iter().filter(|i| i.kind != run::InterpKind::Venv).collect();
    pythons.sort_by_key(|i| std::cmp::Reverse(version_key(&i.version)));
    let uv = run::pyproj::find_tool(Manager::Uv, None);
    let github = match git::github::Gh::find(root) {
        None => GitHub::Missing,
        Some(gh) if gh.signed_in() => GitHub::Ready,
        Some(_) => GitHub::SignedOut,
    };
    Tools { pythons, uv_pythons: uv.as_deref().map(uv_pythons).unwrap_or_default(), uv: uv.is_some(), git: git::installed(), github }
}

fn version_key(v: &str) -> Vec<u32> {
    v.split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect()
}

/// Installs uv into Litebrisk IDE's own environment for it (`run::pyproj::own_tool_env`),
/// with `base` creating that environment. Nothing goes on PATH.
pub fn install_uv(base: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let env = run::pyproj::own_tool_env(Manager::Uv);
    if run::pyproj::own_tool_python(Manager::Uv).is_none() {
        let parent = env.parent().unwrap_or(&env);
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        let mut c = tool(base, parent);
        c.arg("-m").arg("venv").arg(&env);
        run_tool(c, cancel)?;
    }
    let python = run::pyproj::own_tool_python(Manager::Uv).ok_or_else(|| tr("The environment for uv has no Python").to_string())?;
    let mut c = tool(&python, env.parent().unwrap_or(&env));
    c.args(["-m", "pip", "install", "--disable-pip-version-check", "--upgrade", "uv"]);
    run_tool(c, cancel)
}

/// The Python versions uv can use, newest first, as "3.13": installed ones and the ones
/// it downloads. Blocks.
fn uv_pythons(uv: &Path) -> Vec<String> {
    let mut c = Command::new(uv);
    c.args(["python", "list", "--output-format", "json"]).stdin(Stdio::null());
    platform::process::no_window(&mut c);
    match c.output() {
        Ok(out) if out.status.success() => parse_uv_pythons(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    }
}

/// CPython minor versions from `uv python list --output-format json`, newest first, without
/// free-threaded and debug builds.
pub(crate) fn parse_uv_pythons(json: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut v: Vec<(u32, u32)> = Vec::new();
    for it in &items {
        let s = |k: &str| it.get(k).and_then(|x| x.as_str()).unwrap_or("");
        if s("implementation") != "cpython" || !matches!(s("variant"), "" | "default") {
            continue;
        }
        let parts = it.get("version_parts");
        let n = |k: &str| parts.and_then(|p| p.get(k)).and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok());
        let (Some(major), Some(minor)) = (n("major"), n("minor")) else { continue };
        // Pre-releases ("3.15.0a3") stay out.
        if s("version").chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if !v.contains(&(major, minor)) {
            v.push((major, minor));
        }
    }
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.into_iter().map(|(a, b)| format!("{a}.{b}")).collect()
}
