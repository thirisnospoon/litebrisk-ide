//! conda environments: the program that manages them (conda, mamba or micromamba), the
//! environments on this machine and their packages. What is installed is read from the
//! environment's folder; only changes start the program. Those calls block: run them in the
//! background.

use super::packages::{normalize, requirement, Package};
use crate::{InterpKind, Interpreter};
use i18n::{tr, trf};
use platform::python::Layout;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The folder of an environment made for the project.
pub const FOLDER: &str = ".conda";

/// The program that changes conda environments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conda {
    pub exe: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Conda,
    Mamba,
    Micromamba,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Conda, Kind::Mamba, Kind::Micromamba];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Conda => "conda",
            Kind::Mamba => "mamba",
            Kind::Micromamba => "micromamba",
        }
    }

    fn of(exe: &Path) -> Kind {
        let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        Self::ALL.into_iter().find(|k| k.name() == stem).unwrap_or(Kind::Conda)
    }
}

/// The environment `python` belongs to, if conda made it.
pub fn prefix(python: &Path) -> Option<&Path> {
    Layout::host().prefix_of(python).filter(|p| p.join("conda-meta").is_dir())
}

/// The installation that holds the environment `prefix`: `<base>/envs/<name>`, or the base
/// environment itself.
fn base_of(prefix: &Path) -> &Path {
    match prefix.parent() {
        Some(envs) if envs.file_name().is_some_and(|n| n == "envs") => envs.parent().unwrap_or(prefix),
        _ => prefix,
    }
}

fn in_base(base: &Path) -> Option<Conda> {
    let layout = Layout::host();
    Kind::ALL.into_iter().find_map(|kind| {
        let exe = layout.conda_programs(base, kind.name()).into_iter().find(|p| p.is_file())?;
        Some(Conda { exe, kind })
    })
}

impl Conda {
    /// conda, else mamba, else micromamba: of the installation the environment belongs to,
    /// from `CONDA_EXE` / `MAMBA_EXE`, on `PATH`, or where the installers put it.
    pub fn find(prefix: Option<&Path>) -> Option<Conda> {
        if let Some(c) = prefix.and_then(|p| in_base(base_of(p))) {
            return Some(c);
        }
        let named = ["CONDA_EXE", "MAMBA_EXE"].iter().filter_map(std::env::var_os).map(PathBuf::from).find(|p| p.is_file());
        if let Some(exe) = named {
            return Some(Conda { kind: Kind::of(&exe), exe });
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).filter(|d| d.is_absolute()).collect();
        for kind in Kind::ALL {
            let names = Layout::host().program_names(kind.name());
            if let Some(exe) = dirs.iter().flat_map(|d| names.iter().map(|n| d.join(n))).find(|p| p.is_file()) {
                return Some(Conda { exe, kind });
            }
        }
        Layout::host().conda_bases(&platform::dirs::home()?).iter().find_map(|b| in_base(b))
    }

    fn command(&self) -> Command {
        let mut c = Command::new(&self.exe);
        c.env("PYTHONIOENCODING", "utf-8")
            .env("NO_COLOR", "1")
            // `conda env create` has no `-y` in older versions.
            .env("CONDA_ALWAYS_YES", "true")
            .env_remove("VIRTUAL_ENV")
            .env_remove("CONDA_PREFIX")
            .stdin(std::process::Stdio::null());
        if super::offline() {
            c.env("CONDA_OFFLINE", "true");
        }
        platform::process::no_window(&mut c);
        c
    }

    /// Creates an environment with a Python (`"3.12"`, or the newest) in `dir`.
    pub fn create(&self, dir: &Path, python: Option<&str>) -> Command {
        let mut c = self.command();
        c.args(["create", "-y", "-p"]).arg(dir);
        if self.kind == Kind::Micromamba {
            // It has no channel of its own until one is configured.
            c.args(["-c", "conda-forge"]);
        }
        // pip installs what conda does not have.
        c.arg(python.map_or("python".to_string(), |v| format!("python={v}"))).arg("pip");
        c
    }

    /// Creates the environment an `environment.yml` describes in `dir`, whatever name and
    /// prefix the file gives.
    pub fn create_from(&self, dir: &Path, file: &Path) -> Command {
        let mut c = self.command();
        match self.kind {
            Kind::Micromamba => c.args(["create", "-y"]),
            Kind::Conda | Kind::Mamba => c.args(["env", "create"]),
        };
        c.arg("-p").arg(dir).arg("-f").arg(file);
        // `pip:` entries that are files are relative to the environment file.
        if let Some(d) = file.parent() {
            c.current_dir(d);
        }
        c
    }

    fn output(&self, prefix: &Path, args: &[&str]) -> Result<String, String> {
        let out =
            self.command().arg(args[0]).arg("-p").arg(prefix).args(&args[1..]).output().map_err(|e| format!("Cannot run {}: {e}", self.exe.display()))?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            Ok(stdout)
        } else {
            Err(format!("{}\n{stdout}", String::from_utf8_lossy(&out.stderr)))
        }
    }

    /// Installs `name` with conda, or with the environment's pip when conda has no such
    /// package or the requirement is one only pip understands.
    pub fn install(&self, python: &Path, name: &str, version: &str) -> Result<(), String> {
        let spec = requirement(name, version);
        let pip = || super::packages::install(python, &super::packages::Tool::Pip, name, version);
        let Some(prefix) = prefix(python).filter(|_| conda_spec(&spec)) else { return pip() };
        let spec: String = spec.split_whitespace().collect();
        match self.output(prefix, &["install", "-y", &spec]) {
            Ok(_) => Ok(()),
            Err(e) if unknown_package(&e) => pip(),
            Err(e) => Err(error_line(&e)),
        }
    }

    /// Removes `name` with what installed it. conda would silently remove every package that
    /// needs it too: those are named instead, for the user to remove first.
    pub fn uninstall(&self, python: &Path, name: &str) -> Result<(), String> {
        let Some(prefix) = prefix(python).filter(|p| conda_packages(p).iter().any(|k| normalize(&k.name) == normalize(name))) else {
            return super::packages::uninstall(python, &super::packages::Tool::Pip, name);
        };
        let users = dependents(prefix, name);
        if !users.is_empty() {
            let users = if users.len() > 5 { format!("{}, …", users[..5].join(", ")) } else { users.join(", ") };
            return Err(trf("{package} is needed by {packages}: uninstall them first", &[("package", name), ("packages", &users)]));
        }
        self.output(prefix, &["remove", "-y", name]).map(drop).map_err(|e| error_line(&e))
    }

    pub fn upgrade(&self, python: &Path, name: &str) -> Result<(), String> {
        match prefix(python).filter(|p| conda_packages(p).iter().any(|k| normalize(&k.name) == normalize(name))) {
            Some(prefix) => self.output(prefix, &["update", "-y", name]).map(drop).map_err(|e| error_line(&e)),
            None => super::packages::upgrade(python, &super::packages::Tool::Pip, name),
        }
    }

    /// Newer versions: what conda would update, and what pip knows about the packages pip
    /// installed.
    pub fn outdated(&self, python: &Path) -> Result<HashMap<String, String>, String> {
        let prefix = prefix(python).ok_or("not a conda environment")?;
        let all = list(python)?;
        let mut out = match self.output(prefix, &["update", "--all", "--dry-run", "--json"]) {
            Ok(json) => newer(&json, &all),
            Err(e) => return Err(error_line(&e)),
        };
        let by_pip: Vec<String> = all.iter().filter(|p| p.via == PIP).map(|p| normalize(&p.name)).collect();
        if !by_pip.is_empty() {
            let pip = super::packages::outdated(python, &super::packages::Tool::Pip).unwrap_or_default();
            out.extend(pip.into_iter().filter(|(n, _)| by_pip.contains(n)));
        }
        Ok(out)
    }
}

/// [`Package::via`] of an environment where both install packages.
pub const PIP: &str = "pip";
pub const CONDA: &str = "conda";

/// The specs conda reads the way pip does: a name and versions. Extras, markers, addresses
/// and paths are pip's.
fn conda_spec(spec: &str) -> bool {
    spec.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') && spec.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.<>=!~,* +".contains(&b))
}

/// conda, mamba and micromamba each say it their way.
fn unknown_package(output: &str) -> bool {
    let low = output.to_lowercase();
    ["packagesnotfounderror", "not available from current channels", "nothing provides", "no candidates were found", "does not exist (perhaps a typo"]
        .iter()
        .any(|w| low.contains(w))
}

/// The line that says what went wrong: conda ends its report with `SomeError: text`, often
/// with the text on the lines below.
fn error_line(output: &str) -> String {
    let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let at = lines.iter().position(|l| {
        let low = l.to_ascii_lowercase();
        low.starts_with("error") || low.starts_with("critical") || low.split_once(':').is_some_and(|(k, _)| k.ends_with("error") && !k.contains(' '))
    });
    match at {
        Some(i) if lines[i].ends_with(':') => lines[i..].iter().take(2).copied().collect::<Vec<_>>().join(" "),
        Some(i) => lines[i].to_string(),
        None => lines.last().map_or_else(|| tr("failed").to_string(), |l| l.to_string()),
    }
}

/// `conda update --all --dry-run --json`: the versions it would install over the present ones.
fn newer(json: &str, have: &[Package]) -> HashMap<String, String> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).unwrap_or_default();
    let link = v["actions"]["LINK"].as_array().cloned().unwrap_or_default();
    link.iter()
        .filter_map(|p| Some((p["name"].as_str()?, p["version"].as_str()?)))
        .filter(|(name, version)| have.iter().any(|h| h.via == CONDA && h.name == *name && h.version != *version))
        .map(|(name, version)| (normalize(name), version.to_string()))
        .collect()
}

/// The packages conda installed, from the names of `conda-meta/<name>-<version>-<build>.json`.
fn conda_packages(prefix: &Path) -> Vec<Package> {
    let files = std::fs::read_dir(prefix.join("conda-meta")).into_iter().flatten().flatten();
    files
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let mut parts = file.strip_suffix(".json")?.rsplitn(3, '-');
            let (_build, version, name) = (parts.next()?, parts.next()?, parts.next()?);
            Some(Package { name: name.to_string(), version: version.to_string(), via: CONDA })
        })
        .collect()
}

/// Everything in the environment of `python`: conda's packages, and those pip put beside
/// them.
pub fn list(python: &Path) -> Result<Vec<Package>, String> {
    let prefix = prefix(python).ok_or("not a conda environment")?;
    let mut all = conda_packages(prefix);
    let known: Vec<String> = all.iter().map(|p| normalize(&p.name)).collect();
    let dists = super::installed::dists(python).unwrap_or_default();
    all.extend(dists.into_iter().filter(|(name, d)| !known.contains(name) && d.installer().as_deref() != Some(CONDA)).map(|(name, d)| Package {
        name: d.name().unwrap_or(name),
        version: d.version,
        via: PIP,
    }));
    all.sort_by_key(|p| p.name.to_lowercase());
    Ok(all)
}

/// The conda packages of `prefix` that need `name`.
fn dependents(prefix: &Path, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(prefix.join("conda-meta")).into_iter().flatten().flatten() {
        if e.path().extension().is_none_or(|x| x != "json") {
            continue;
        }
        let v: serde_json::Value = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let needs = v["depends"].as_array().is_some_and(|d| d.iter().filter_map(|s| s.as_str()?.split_whitespace().next()).any(|n| n == name));
        if let Some(user) = v["name"].as_str().filter(|n| needs && *n != name) {
            out.push(user.to_string());
        }
    }
    out.sort();
    out
}

/// The interpreter of the conda environment at `prefix`, read from its folder.
pub fn interpreter(prefix: &Path) -> Option<Interpreter> {
    let path = Layout::host().prefix_python(prefix);
    if !prefix.join("conda-meta").is_dir() || !path.is_file() {
        return None;
    }
    let version = conda_packages(prefix).into_iter().find(|p| p.name == "python").map(|p| p.version).unwrap_or_default();
    Some(Interpreter { path, version, kind: InterpKind::Conda })
}

/// The conda environments of this machine: the ones conda recorded for the user, and those
/// in the installers' usual folders. Nothing is started.
pub fn environments() -> Vec<Interpreter> {
    let Some(home) = platform::dirs::home() else { return Vec::new() };
    let mut prefixes: Vec<PathBuf> = std::fs::read_to_string(home.join(".conda").join("environments.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        // A share that is away would block for seconds.
        .filter(|l| !l.is_empty() && !platform::fs::remote_or_device(l))
        .map(PathBuf::from)
        .collect();
    for base in Layout::host().conda_bases(&home).into_iter().filter(|b| b.is_dir()) {
        prefixes.extend(std::fs::read_dir(base.join("envs")).into_iter().flatten().flatten().map(|e| e.path()));
        prefixes.push(base);
    }
    let mut out: Vec<Interpreter> = Vec::new();
    for i in prefixes.iter().filter_map(|p| interpreter(p)) {
        if !out.iter().any(|o| platform::fs::same_path(&o.path, &i.path)) {
            out.push(i);
        }
    }
    out
}

/// The project's environment file.
pub fn environment_file(root: &Path) -> Option<PathBuf> {
    ["environment.yml", "environment.yaml"].iter().map(|n| root.join(n)).find(|p| p.is_file())
}

/// The variables of `conda env config vars set`, which activating the environment sets.
pub fn variables(prefix: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(prefix.join("conda-meta").join("state")).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let vars = v["env_vars"].as_object().cloned().unwrap_or_default();
    vars.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).filter(|(_, v)| v != "***unset***").collect()
}

/// Keeps a new environment in the project out of Git, as `venv` and uv do with theirs.
pub fn ignore_in_git(prefix: &Path) -> std::io::Result<()> {
    std::fs::write(prefix.join(".gitignore"), "# Created by Litebrisk IDE\n*\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(tag: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("litebrisk-conda-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let prefix = base.join("envs").join("наука 1");
        std::fs::create_dir_all(prefix.join("conda-meta")).unwrap();
        let python = Layout::host().prefix_python(&prefix);
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(&python, "").unwrap();
        for (name, version, depends) in
            [("python", "3.12.4", "[]"), ("numpy", "1.26.4", "[\"python >=3.12\"]"), ("pandas", "2.2.2", "[\"numpy >=1.26\", \"python\"]"), ("ca-certificates", "2024.7.4", "[]")]
        {
            let json = format!("{{\"name\": \"{name}\", \"version\": \"{version}\", \"depends\": {depends}}}");
            std::fs::write(prefix.join("conda-meta").join(format!("{name}-{version}-h1_0.json")), json).unwrap();
        }
        std::fs::write(prefix.join("conda-meta").join("history"), "").unwrap();
        let site = if cfg!(windows) { prefix.join("Lib").join("site-packages") } else { prefix.join("lib").join("python3.12").join("site-packages") };
        for (dir, name, installer) in [("numpy-1.26.4", "numpy", "conda"), ("Flask_Login-0.6.3", "Flask-Login", "pip"), ("opencv_python-4.9", "opencv-python", "conda")] {
            let d = site.join(format!("{dir}.dist-info"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("METADATA"), format!("Metadata-Version: 2.1\r\nName: {name}\r\nVersion: 1\r\n\r\nName: no\r\n")).unwrap();
            std::fs::write(d.join("INSTALLER"), format!("{installer}\n")).unwrap();
        }
        (base, python)
    }

    #[test]
    fn lists_what_conda_and_pip_installed() {
        let (base, python) = env("list");
        let got: Vec<(String, String, &str)> = list(&python).unwrap().into_iter().map(|p| (p.name, p.version, p.via)).collect();
        let want = [
            ("ca-certificates", "2024.7.4", CONDA),
            ("Flask-Login", "0.6.3", PIP),
            ("numpy", "1.26.4", CONDA),
            ("pandas", "2.2.2", CONDA),
            ("python", "3.12.4", CONDA),
        ];
        assert_eq!(got, want.map(|(n, v, w)| (n.to_string(), v.to_string(), w)));
        let prefix = prefix(&python).unwrap();
        assert_eq!(dependents(prefix, "numpy"), ["pandas"]);
        assert!(dependents(prefix, "pandas").is_empty());
        let i = interpreter(prefix).unwrap();
        assert_eq!((i.version.as_str(), i.kind), ("3.12.4", InterpKind::Conda));
        assert_eq!(base_of(prefix), base);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_needed_package_stays() {
        let (base, python) = env("remove");
        let conda = Conda { exe: base.join("no-conda"), kind: Kind::Conda };
        let e = conda.uninstall(&python, "numpy").unwrap_err();
        assert!(e.contains("pandas"), "{e}");
        assert!(conda.uninstall(&python, "pandas").unwrap_err().contains("no-conda"), "conda is asked");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn variables_of_the_environment() {
        let (base, python) = env("vars");
        let p = prefix(&python).unwrap();
        assert!(variables(p).is_empty());
        std::fs::write(p.join("conda-meta").join("state"), r#"{"version": 1, "env_vars": {"A": "1", "B": "***unset***", "C": 3}}"#).unwrap();
        assert_eq!(variables(p), HashMap::from([("A".to_string(), "1".to_string())]));
        std::fs::write(p.join("conda-meta").join("state"), "{broken").unwrap();
        assert!(variables(p).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn specs_for_conda_or_pip() {
        for s in ["numpy", "numpy==1.26", "ruamel.yaml>=0.17,<1", "_libgcc_mutex", "numpy >= 1.2"] {
            assert!(conda_spec(s), "{s}");
        }
        for s in ["requests[socks]", "x ; python_version > '3'", "git+https://h/x.git", "./local", "-y", "", "x @ file:///x"] {
            assert!(!conda_spec(s), "{s}");
        }
    }

    #[test]
    fn reads_reports() {
        assert!(unknown_package("PackagesNotFoundError: The following packages are not available from current channels:\n\n  - foo\n"));
        assert!(!unknown_package("CondaHTTPError: HTTP 000 CONNECTION FAILED for url <https://x>"));
        assert_eq!(error_line("Solving: failed\n\nCondaHTTPError: HTTP 000 CONNECTION FAILED\nElapsed: -\n"), "CondaHTTPError: HTTP 000 CONNECTION FAILED");
        assert_eq!(error_line("UnsatisfiableError:\n\n  - a needs b\n"), "UnsatisfiableError: - a needs b");
        assert_eq!(error_line(""), "failed");
        let have = [Package { name: "numpy".into(), version: "1".into(), via: CONDA }, Package { name: "six".into(), version: "1".into(), via: CONDA }];
        let json = r#"{"actions": {"LINK": [{"name": "numpy", "version": "2"}, {"name": "six", "version": "1"}, {"name": "new", "version": "1"}]}}"#;
        assert_eq!(newer(json, &have), HashMap::from([("numpy".to_string(), "2".to_string())]));
        assert!(newer(r#"{"message": "All requested packages already installed.", "success": true}"#, &have).is_empty());
        assert!(newer("not json", &have).is_empty());
    }

    #[test]
    fn command_lines() {
        let args = |c: Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let c = |kind| Conda { exe: "conda".into(), kind };
        assert_eq!(args(c(Kind::Conda).create(Path::new("e"), Some("3.12"))), ["create", "-y", "-p", "e", "python=3.12", "pip"]);
        assert_eq!(args(c(Kind::Micromamba).create(Path::new("e"), None)), ["create", "-y", "-p", "e", "-c", "conda-forge", "python", "pip"]);
        assert_eq!(args(c(Kind::Conda).create_from(Path::new("e"), Path::new("environment.yml"))), ["env", "create", "-p", "e", "-f", "environment.yml"]);
        assert_eq!(args(c(Kind::Micromamba).create_from(Path::new("e"), Path::new("x.yml"))), ["create", "-y", "-p", "e", "-f", "x.yml"]);
        assert_eq!(Kind::of(Path::new("C:/x/Mamba.exe")), Kind::Mamba);
    }
}
