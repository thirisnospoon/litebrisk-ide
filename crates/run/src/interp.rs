//! Python interpreter discovery: project virtualenvs (instant, from `pyvenv.cfg`), then
//! conda / `py -0p` / `PATH` (probed in the background, each with a 3 s limit).

use platform::python::Layout;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterpKind {
    Venv,
    Conda,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interpreter {
    pub path: PathBuf,
    /// "3.12.1"; empty when unknown.
    pub version: String,
    pub kind: InterpKind,
}

impl Interpreter {
    /// "3.12" from "3.12.1".
    pub fn short_version(&self) -> String {
        self.version.split('.').take(2).collect::<Vec<_>>().join(".")
    }

    /// Status bar label: "Python 3.12 (myproject)" for a project venv,
    /// "Python 3.12 (envname)" for other venvs, "Python 3.12" for a system interpreter.
    pub fn label(&self, root: &Path) -> String {
        let v = if self.version.is_empty() { "Python".to_string() } else { format!("Python {}", self.short_version()) };
        match self.kind {
            InterpKind::System => v,
            InterpKind::Venv | InterpKind::Conda => {
                let Some(dir) = Self::venv_dir_of(&self.path).or_else(|| Layout::host().prefix_of(&self.path).map(Path::to_path_buf)) else { return v };
                let dir_name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if let Some(project) = poetry_env_project(&dir_name) {
                    return format!("{v} Poetry ({project})");
                }
                let name = if dir.parent() == Some(root) { root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { dir_name };
                format!("{v} ({name})")
            }
        }
    }

    /// The environment directory for an interpreter inside a venv (`<dir>/Scripts/python.exe`
    /// or `<dir>/bin/python`), detected by `pyvenv.cfg`.
    pub fn venv_dir_of(python: &Path) -> Option<PathBuf> {
        let dir = python.parent()?.parent()?;
        dir.join("pyvenv.cfg").is_file().then(|| dir.to_path_buf())
    }
}

/// `<dir>/Scripts/python.exe` on Windows, `<dir>/bin/python` elsewhere, if it exists.
pub fn venv_python(dir: &Path) -> Option<PathBuf> {
    Layout::host().venv_pythons(dir).into_iter().find(|p| p.is_file())
}

/// The project name in a Poetry environment's folder name, `<project>-<8-char hash>-py3.12`.
fn poetry_env_project(dir_name: &str) -> Option<&str> {
    let (rest, py) = dir_name.rsplit_once("-py")?;
    if py.is_empty() || !py.chars().all(|c| c.is_ascii_digit() || c == '.') || rest.len() < 10 || !rest.is_char_boundary(rest.len() - 9) {
        return None;
    }
    let (project, hash) = rest.split_at(rest.len() - 9);
    (hash.starts_with('-') && hash[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then_some(project)
}

/// The Python version a virtual environment records in its `pyvenv.cfg` ("3.12.1"), or "".
pub fn venv_version(dir: &Path) -> String {
    pyvenv_version(dir)
}

fn pyvenv_version(dir: &Path) -> String {
    let Ok(cfg) = std::fs::read_to_string(dir.join("pyvenv.cfg")) else { return String::new() };
    let mut found = String::new();
    for line in cfg.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim();
        let v = v.trim();
        // `version` (venv), `version_info` (uv, virtualenv: "3.12.1.final.0").
        if k == "version" || (k == "version_info" && found.is_empty()) {
            found = v.split('.').take(3).collect::<Vec<_>>().join(".");
        }
    }
    found
}

/// Virtualenvs and conda environments inside the project, in order of preference. No process
/// is started.
pub fn project_venvs(root: &Path) -> Vec<Interpreter> {
    let mut out = Vec::new();
    for name in [".venv", "venv", "env", ".env", crate::env::conda::FOLDER] {
        let dir = root.join(name);
        if !dir.join("pyvenv.cfg").is_file() {
            out.extend(crate::env::conda::interpreter(&dir));
        } else if let Some(path) = venv_python(&dir) {
            out.push(Interpreter { path, version: pyvenv_version(&dir), kind: InterpKind::Venv });
        }
    }
    out
}

fn hidden(cmd: &mut Command) -> &mut Command {
    platform::process::no_window(cmd);
    cmd.stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped())
}

/// Run a command with a time limit and return its stdout.
pub(crate) fn output_within(cmd: &mut Command, limit: Duration) -> Option<String> {
    let mut child = hidden(cmd).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut b);
        // One line that is not UTF-8 (a path in `py -0p`'s list) must not cost the others.
        String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    });
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return reader.join().ok(),
            Ok(Some(_)) => return None,
            Ok(None) if t0.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return None,
        }
    }
}

/// Prints the executable, the version, whether it is a venv and whether it is a conda
/// environment, one per line. `-I` makes Python ignore `PYTHONIOENCODING`, so a pipe would get
/// the ANSI code page and a path such as `C:\Users\Иван\.venv` would fail to print; the
/// script writes UTF-8 bytes itself (`-X utf8` does the same from 3.7 on).
const PROBE: &str = "import sys,os\n\
o=[sys.executable,'%d.%d.%d'%sys.version_info[:3],str(sys.prefix!=sys.base_prefix),str('conda-meta' in os.listdir(sys.prefix))]\n\
sys.stdout.buffer.write(('\\n'.join(o)+'\\n').encode('utf-8','surrogateescape'))\n";

/// Ask an interpreter for its real executable and version. Resolves launcher stubs such as
/// `WindowsApps\python.exe`; returns `None` for stubs that only open the Store.
pub fn probe(python: &Path) -> Option<Interpreter> {
    let out = output_within(Command::new(python).args(["-I", "-X", "utf8", "-c", PROBE]), Duration::from_secs(3))?;
    let mut lines = out.lines().map(str::trim);
    let exe = PathBuf::from(lines.next().filter(|l| !l.is_empty())?);
    let version = lines.next().unwrap_or("").to_string();
    let venv = lines.next() == Some("True");
    let conda = lines.next() == Some("True");
    let kind = if venv {
        InterpKind::Venv
    } else if conda {
        InterpKind::Conda
    } else {
        InterpKind::System
    };
    Some(Interpreter { path: exe, version, kind })
}

/// Do both paths start the same Python? The one of a virtual environment is a link to its base
/// outside Windows, so there the environment tells them apart, not the file.
pub(crate) fn same_python(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    match (Interpreter::venv_dir_of(a), Interpreter::venv_dir_of(b)) {
        (Some(a), Some(b)) => real(&a) == real(&b),
        (None, None) => real(a) == real(b),
        _ => false,
    }
}

/// Every interpreter we can find: project venvs, `$VIRTUAL_ENV`, `$CONDA_PREFIX`, the Windows
/// `py` launcher's list, `python3`/`python` on `PATH`, then the user's conda environments.
/// Slow (starts processes): call it off the UI thread.
pub fn discover_all(root: &Path) -> Vec<Interpreter> {
    let mut out = project_venvs(root);
    let mut candidates: Vec<PathBuf> = Vec::new();
    // A Poetry project's environment usually lives in Poetry's cache, outside the project.
    // Not in restricted mode: Poetry reads the project's poetry.toml and may run its Python.
    if !platform::trust::restricted() && crate::pyproj::detect(root) == Some(crate::pyproj::Manager::Poetry) {
        if let Some(py) = crate::pyproj::find_tool(crate::pyproj::Manager::Poetry, None).and_then(|p| crate::pyproj::poetry_env_python(&p, root)) {
            candidates.push(py);
        }
    }
    for var in ["VIRTUAL_ENV", "CONDA_PREFIX"] {
        if let Some(d) = std::env::var_os(var) {
            let d = PathBuf::from(d);
            candidates.extend(venv_python(&d).or_else(|| Some(Layout::host().prefix_python(&d))));
        }
    }
    if cfg!(windows) {
        if let Some(list) = output_within(Command::new("py").arg("-0p"), Duration::from_secs(3)) {
            for line in list.lines() {
                // " -V:3.12 *        C:\Program Files\Python312\python.exe"
                if let Some(i) = line.find(":\\") {
                    candidates.push(PathBuf::from(line[i.saturating_sub(1)..].trim()));
                }
            }
        }
    }
    let names = Layout::host().python_names();
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for n in names {
                let p = dir.join(n);
                if p.is_file() {
                    candidates.push(p);
                }
            }
        }
    }
    probe_all(&mut out, candidates, probe);
    for i in crate::env::conda::environments() {
        if !out.iter().any(|o| same_python(&o.path, &i.path)) {
            out.push(i);
        }
    }
    out
}

/// Probe the candidates at the same time (each starts a Python, up to 3 s), then add the
/// results in candidate order, leaving out ones already in `out`.
fn probe_all(out: &mut Vec<Interpreter>, candidates: Vec<PathBuf>, probe: impl Fn(&Path) -> Option<Interpreter> + Sync) {
    let mut fresh: Vec<PathBuf> = Vec::new();
    for c in candidates {
        if c.exists() && !out.iter().any(|i| same_python(&i.path, &c)) && !fresh.iter().any(|f| same_python(f, &c)) {
            fresh.push(c);
        }
    }
    let probe = &probe;
    let found: Vec<Option<Interpreter>> = std::thread::scope(|s| {
        let handles: Vec<_> = fresh.iter().map(|c| s.spawn(move || probe(c))).collect();
        handles.into_iter().map(|h| h.join().ok().flatten()).collect()
    });
    for i in found.into_iter().flatten() {
        if !out.iter().any(|o| same_python(&o.path, &i.path)) {
            out.push(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_run_together_and_keep_their_order() {
        let d = std::env::temp_dir().join(format!("litebrisk-probe-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let names = ["a.exe", "b.exe", "c.exe", "d.exe"];
        for n in names {
            std::fs::write(d.join(n), "").unwrap();
        }
        let interp = |p: &Path| Interpreter { path: p.to_path_buf(), version: "3.12".into(), kind: InterpKind::System };
        let mut out = vec![interp(&d.join("a.exe"))];
        let mut candidates: Vec<PathBuf> = names.iter().map(|n| d.join(n)).collect();
        candidates.push(d.join("b.exe"));
        candidates.push(d.join("missing.exe"));
        // Each probe waits (a few seconds at most) for another one to be running beside it, so
        // probes that run one after another never see two at once, however slow the machine.
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let probe = |p: &Path| {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while most.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            running.fetch_sub(1, Ordering::SeqCst);
            // `d.exe` is a launcher for `b.exe`.
            (!p.ends_with("c.exe")).then(|| interp(&if p.ends_with("d.exe") { d.join("b.exe") } else { p.to_path_buf() }))
        };
        probe_all(&mut out, candidates, probe);
        assert!(most.load(Ordering::SeqCst) >= 2, "the probes ran one after another");
        let got: Vec<_> = out.iter().map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(got, ["a.exe", "b.exe"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(unix)]
    fn an_environment_does_not_hide_its_base() {
        let d = std::env::temp_dir().join(format!("litebrisk-same-python-{}", std::process::id()));
        for dir in ["usr", ".venv/bin", "other/bin"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        let base = d.join("usr/python3.14");
        std::fs::write(&base, "").unwrap();
        let link = |at: &str| {
            std::os::unix::fs::symlink(&base, d.join(at)).unwrap();
            d.join(at)
        };
        let (python3, venv, venv3, other) = (link("usr/python3"), link(".venv/bin/python"), link(".venv/bin/python3"), link("other/bin/python"));
        for env in [".venv", "other"] {
            std::fs::write(d.join(env).join("pyvenv.cfg"), "version = 3.14.4\n").unwrap();
        }
        assert!(same_python(&base, &python3) && same_python(&venv, &venv3));
        assert!(!same_python(&base, &venv) && !same_python(&venv, &python3) && !same_python(&venv, &other));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A venv in a folder whose name is not in the ANSI code page is still found.
    #[test]
    fn probes_a_venv_in_a_non_ascii_folder() {
        let names = Layout::host().python_names();
        let base = std::env::var_os("PATH")
            .into_iter()
            .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .flat_map(|d| names.iter().map(move |n| d.join(n)))
            .filter(|p| p.is_file())
            .find_map(|p| probe(&p));
        let Some(base) = base else {
            platform::skip_test("python", "probe_in_non_ascii_path");
            return;
        };
        let d = std::env::temp_dir().join(format!("litebrisk-probe-utf8-{}", std::process::id())).join("venv тест ü");
        let _ = std::fs::remove_dir_all(&d);
        let made = Command::new(&base.path).args(["-m", "venv", "--without-pip"]).arg(&d).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if !made.is_ok_and(|s| s.success()) {
            platform::skip_test("python", "probe_in_non_ascii_path (venv)");
            return;
        }
        let py = venv_python(&d).expect("venv python");
        let got = probe(&py).expect("the venv is probed");
        assert_eq!(got.kind, InterpKind::Venv);
        assert!(got.path.to_string_lossy().contains("venv тест ü"), "{}", got.path.display());
        assert!(got.path.is_file(), "{}", got.path.display());
        assert_eq!(got.version, base.version);
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    #[test]
    fn poetry_env_names() {
        assert_eq!(poetry_env_project("smokepoetry-nLnZ7pEb-py3.14"), Some("smokepoetry"));
        assert_eq!(poetry_env_project("my-app-a_-B9zQ1-py3.12"), Some("my-app"));
        assert_eq!(poetry_env_project(".venv"), None);
        assert_eq!(poetry_env_project("tools-py3"), None);
    }
}
