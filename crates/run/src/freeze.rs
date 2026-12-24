//! An executable of a script, made by PyInstaller: the choices of its window, the run
//! configuration they become, where the result is, and what the usual failures mean.

use crate::script_form::quoted;
use crate::{RunConfig, RunKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PACKAGE: &str = "pyinstaller";
pub const MODULE: &str = "PyInstaller";

/// The choices, kept for the project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Build {
    /// Relative to the project, or absolute.
    pub script: String,
    /// Of the executable; empty: the script's.
    pub name: String,
    /// One file that unpacks itself on every start, else a folder.
    pub one_file: bool,
    /// Without a console window.
    pub windowed: bool,
    pub icon: String,
    /// Files and folders the program reads while it runs, kept at the same place beside it.
    pub data: Vec<String>,
    /// Modules PyInstaller does not find by itself.
    pub hidden: Vec<String>,
}

fn state_file(root: &Path) -> PathBuf {
    project::state_file(root, "executable.json")
}

/// The choices of the last build of this project.
pub fn load(root: &Path) -> Option<Build> {
    serde_json::from_str(&std::fs::read_to_string(state_file(root)).ok()?).ok()
}

pub fn save(root: &Path, b: &Build) -> std::io::Result<()> {
    project::create_state_dir(root)?;
    platform::fs::write_atomic(&state_file(root), serde_json::to_string_pretty(b)?.as_bytes())
}

/// What cannot be built, before PyInstaller is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NoScript,
    /// This file is not there.
    Missing(String),
    /// Windows takes only `.ico` (and `.exe`) without Pillow.
    Icon,
    /// Not a name of a file.
    Name,
}

impl Build {
    pub fn program_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        Path::new(self.script.trim()).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn problem(&self, root: &Path) -> Option<Problem> {
        if self.script.trim().is_empty() {
            return Some(Problem::NoScript);
        }
        let name = self.program_name();
        if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || name.starts_with(['-', '.']) || name.ends_with('.') {
            return Some(Problem::Name);
        }
        let mut files = vec![self.script.trim()];
        files.extend(self.data.iter().map(|d| d.trim()));
        files.extend(Some(self.icon.trim()).filter(|i| !i.is_empty()));
        if let Some(f) = files.into_iter().find(|f| !crate::resolve(root, f).exists()) {
            return Some(Problem::Missing(f.to_string()));
        }
        let icon = Path::new(self.icon.trim()).extension().map(|e| e.to_string_lossy().to_lowercase());
        (cfg!(windows) && icon.is_some_and(|e| e != "ico" && e != "exe")).then_some(Problem::Icon)
    }

    /// An ordinary module configuration; PyInstaller reads the relative paths from the
    /// project's folder, where it runs.
    pub fn config(&self, root: &Path) -> RunConfig {
        let mut args: Vec<String> = ["--noconfirm", "--clean", if self.one_file { "--onefile" } else { "--onedir" }, if self.windowed { "--windowed" } else { "--console" }]
            .map(str::to_string)
            .to_vec();
        if !self.name.trim().is_empty() {
            args.extend(["--name".into(), quoted(self.name.trim())]);
        }
        if !self.icon.trim().is_empty() {
            args.extend(["--icon".into(), quoted(self.icon.trim())]);
        }
        for d in self.data.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
            args.extend(["--add-data".into(), quoted(&format!("{d}{}{}", platform::shell::path_separator(), destination(d, crate::resolve(root, d).is_dir())))]);
        }
        for m in self.hidden.iter().map(|m| m.trim()).filter(|m| !m.is_empty()) {
            args.extend(["--hidden-import".into(), quoted(m)]);
        }
        args.push(quoted(self.script.trim()));
        RunConfig { name: format!("Build {}", self.program_name()), kind: RunKind::Python, module: true, target: MODULE.into(), parameters: args.join(" "), ..Default::default() }
    }

    /// The executable PyInstaller makes.
    pub fn result(&self, root: &Path) -> PathBuf {
        let name = self.program_name();
        let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let dist = root.join("dist");
        if self.one_file { dist.join(exe) } else { dist.join(name).join(exe) }
    }
}

/// Where a data file goes: beside the program as it is beside the script's project, so that
/// the same relative path finds it.
fn destination(data: &str, folder: bool) -> String {
    let p = Path::new(data);
    if p.is_absolute() || data.starts_with("..") {
        return ".".into();
    }
    // What is in a folder is copied into the folder named.
    let to = if folder { p } else { p.parent().unwrap_or(Path::new("")) };
    let to = to.to_string_lossy().replace('\\', "/");
    if to.is_empty() { ".".into() } else { to }
}

/// The size of the result: of the file, or of its whole folder.
pub fn size(exe: &Path, one_file: bool) -> u64 {
    let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    if one_file {
        return len(exe);
    }
    let (mut total, mut dirs) = (0, exe.parent().map(Path::to_path_buf).into_iter().collect::<Vec<_>>());
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                Ok(t) if t.is_file() => total += len(&e.path()),
                _ => {}
            }
        }
    }
    total
}

/// Why a build failed, or the program it made does not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The program imports this module in a way PyInstaller does not see.
    HiddenImport(String),
    /// PyInstaller does not find a module it was told to add.
    NotInstalled(String),
    /// The program did not find this file, which was not put beside it.
    DataFile(String),
    /// PyInstaller did not find this file.
    NoSuchData(String),
    Antivirus,
    /// The old executable is running, or its folder is open.
    InUse(String),
    Icon,
    /// This Python was built without a shared library (Linux).
    NoSharedPython,
    Recursion,
    DiskFull,
}

fn between<'a>(line: &'a str, before: &str, after: &str) -> Option<&'a str> {
    let rest = line.split_once(before)?.1;
    Some(rest.split_once(after)?.0).filter(|s| !s.is_empty())
}

fn module(line: &str) -> Option<&str> {
    between(line, "No module named '", "'").or_else(|| between(line, "PackageNotFoundError: No package metadata was found for ", "\n"))
}

/// The causes the output of a build (`built` false), or of the program it made, proves; the
/// first is the one to deal with first.
pub fn causes(output: &str, built: bool) -> Vec<Cause> {
    let mut out = Vec::new();
    let mut add = |c: Cause| {
        if !out.contains(&c) {
            out.push(c);
        }
    };
    for line in output.lines().map(str::trim) {
        let lower = line.to_lowercase();
        if lower.contains("winerror 225") || lower.contains("virus or potentially unwanted software") {
            add(Cause::Antivirus);
        } else if lower.contains("no space left on device") || lower.contains("winerror 112") {
            add(Cause::DiskFull);
        } else if let Some(m) = module(line) {
            // While building, a missing module is PyInstaller itself or one of its hooks.
            add(if built { Cause::HiddenImport(m.to_string()) } else { Cause::NotInstalled(m.to_string()) });
        } else if let Some(m) = between(line, "Hidden import \"", "\" not found").or_else(|| between(line, "Hidden import '", "' not found")) {
            add(Cause::NotInstalled(m.to_string()));
        } else if built {
            if let Some(f) = lower.contains("no such file or directory").then(|| last_quoted(line)).flatten() {
                add(Cause::DataFile(f.replace("\\\\", "\\")));
            }
        } else if let Some(f) = between(line, "Unable to find '", "' when adding") {
            add(Cause::NoSuchData(f.to_string()));
        } else if lower.contains("permissionerror") && (lower.contains("dist") || lower.contains("winerror 5]") || lower.contains("winerror 32]")) {
            add(Cause::InUse(last_quoted(line).unwrap_or_default().replace("\\\\", "\\")));
        } else if lower.contains("icon") && (lower.contains("not found") || lower.contains("pillow") || lower.contains("correct format")) {
            add(Cause::Icon);
        } else if lower.contains("python library not found") || lower.contains("python shared library") || lower.contains("--enable-shared") {
            add(Cause::NoSharedPython);
        } else if lower.contains("recursionerror") || lower.contains("recursion limit") {
            add(Cause::Recursion);
        }
    }
    out
}

/// The last text in quotes of a line: the path of an `OSError`.
fn last_quoted(line: &str) -> Option<&str> {
    let line = line.trim_end();
    let q = line.chars().next_back().filter(|c| matches!(c, '\'' | '"'))?;
    let inner = &line[..line.len() - 1];
    Some(&inner[inner.rfind(q)? + 1..]).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> Build {
        Build { script: "src/my app.py".into(), one_file: true, windowed: true, icon: "a.ico".into(), data: vec!["assets".into(), "conf/x y.json".into(), "top.txt".into()], hidden: vec!["pkg.plug".into()], ..Default::default() }
    }

    #[test]
    fn choices_as_a_configuration() {
        let root = std::env::temp_dir().join(format!("litebrisk-freeze-args-{}", std::process::id()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        let c = build().config(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let sep = platform::shell::path_separator();
        assert_eq!((c.name.as_str(), c.module, c.target.as_str()), ("Build my app", true, "PyInstaller"));
        let args = crate::split_args(&c.parameters);
        let want = [
            "--noconfirm", "--clean", "--onefile", "--windowed", "--icon", "a.ico", "--add-data", &format!("assets{sep}assets"), "--add-data", &format!("conf/x y.json{sep}conf"), "--add-data",
            &format!("top.txt{sep}."), "--hidden-import", "pkg.plug", "src/my app.py",
        ];
        assert_eq!(args, want);
        let cmd = crate::build(Path::new("proj"), &c, Path::new("python"));
        assert_eq!(cmd.args[..2], ["-m", "PyInstaller"]);
        assert_eq!(cmd.cwd, Path::new("proj"));
        let plain = Build { script: "a.py".into(), name: "Tool".into(), ..Default::default() };
        assert_eq!(plain.config(&root).parameters, "--noconfirm --clean --onedir --console --name Tool a.py");
        assert_eq!(plain.result(Path::new("p")), Path::new("p").join("dist").join("Tool").join(format!("Tool{}", std::env::consts::EXE_SUFFIX)));
    }

    #[test]
    fn what_cannot_be_built() {
        let root = std::env::temp_dir().join(format!("litebrisk freeze é {}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert_eq!(Build::default().problem(&root), Some(Problem::NoScript));
        let mut b = Build { script: "src/a.py".into(), ..Default::default() };
        assert_eq!(b.problem(&root), Some(Problem::Missing("src/a.py".into())));
        std::fs::write(root.join("src/a.py"), "").unwrap();
        assert_eq!(b.problem(&root), None);
        b.name = "a/b".into();
        assert_eq!(b.problem(&root), Some(Problem::Name));
        b.name.clear();
        b.data = vec!["none".into()];
        assert_eq!(b.problem(&root), Some(Problem::Missing("none".into())));
        b.data.clear();
        std::fs::write(root.join("i.png"), "").unwrap();
        b.icon = "i.png".into();
        assert_eq!(b.problem(&root), cfg!(windows).then_some(Problem::Icon));
        save(&root, &b).unwrap();
        assert_eq!(load(&root), Some(b));
        std::fs::write(state_file(&root), "{broken").unwrap();
        assert_eq!(load(&root), None);
        let _ = std::fs::remove_dir_all(state_file(&root).parent().unwrap());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn usual_failures() {
        let c = |s: &str, built| causes(s, built);
        assert_eq!(c("Traceback\nModuleNotFoundError: No module named 'pkg.plug'\n[PYI-1:ERROR] Failed to execute script", true), [Cause::HiddenImport("pkg.plug".into())]);
        assert_eq!(c("120 ERROR: Hidden import 'nope' not found\n9 ERROR: Hidden import \"nope\" not found!", false), [Cause::NotInstalled("nope".into())]);
        assert_eq!(c("FileNotFoundError: [Errno 2] No such file or directory: 'assets\\\\é.png'", true), [Cause::DataFile("assets\\é.png".into())]);
        assert_eq!(c("ERROR: Unable to find 'C:\\p\\x.txt' when adding binary and data files.", false), [Cause::NoSuchData("C:\\p\\x.txt".into())]);
        assert_eq!(c("OSError: [WinError 225] Operation did not complete successfully because the file contains a virus or potentially unwanted software", false), [Cause::Antivirus]);
        assert_eq!(c("PermissionError: [WinError 5] Access is denied: 'C:\\\\p\\\\dist\\\\app.exe'", false), [Cause::InUse("C:\\p\\dist\\app.exe".into())]);
        assert_eq!(c("ValueError: Received icon image 'a.png' which exists but is not in the correct format.", false), [Cause::Icon]);
        assert_eq!(c("  * Python library not found: libpython3.12.so.1.0", false), [Cause::NoSharedPython]);
        assert!(c("", true).is_empty() && c("ZeroDivisionError: division by zero", true).is_empty());
    }

    #[test]
    fn sizes() {
        let dir = std::env::temp_dir().join(format!("litebrisk-size-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        std::fs::write(dir.join("a.exe"), "12345").unwrap();
        std::fs::write(dir.join("in/b"), "123").unwrap();
        assert_eq!((size(&dir.join("a.exe"), true), size(&dir.join("a.exe"), false)), (5, 8));
        assert_eq!(size(&dir.join("none"), true), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
