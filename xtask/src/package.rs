//! The package of the program for this system:
//!
//! - Windows: `dist/litebrisk-ide-<version>-windows-x64.zip`, portable (the `portable` marker
//!   keeps settings next to the exe); the setup carries it.
//! - Linux: `dist/litebrisk-ide-<version>-linux-x64.tar.gz`, run from where it is unpacked or
//!   installed for the user with `litebrisk-ide --install`; settings in `~/.config/litebrisk-ide`.
//!
//! Both hold the program, the README and licenses, debugpy, ty and ruff in `lib/`, the icon and
//! the third-party notices. With `LITEBRISK_IDE_UPDATE_KEY_FILE` set, `<package>.sig.json`, the
//! signed update manifest, goes next to it (`sign_update` in main.rs).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn run(args: &[String]) -> ExitCode {
    let mut no_build = false;
    for a in args {
        match a.as_str() {
            "--no-build" => no_build = true,
            "-h" | "--help" => {
                println!("usage: cargo xtask package-portable [--no-build]\n\n  --no-build   package the litebrisk-ide already in target/release");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("package-portable: unknown argument {other}");
                return ExitCode::from(2);
            }
        }
    }
    match package(&crate::root(), no_build) {
        Ok(zip) => {
            let size = std::fs::metadata(&zip).map_or(0, |m| m.len());
            println!("Packaged {} ({} MB)", zip.display(), crate::mb(size as f64));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("package-portable: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `version = "…"` of the workspace: the first line of Cargo.toml that starts with it.
pub fn version(cargo_toml: &str) -> Option<String> {
    cargo_toml.lines().find_map(|l| {
        let v = l.strip_prefix("version")?.trim_start().strip_prefix('=')?.trim_start().strip_prefix('"')?;
        v.split_once('"').map(|(v, _)| v.to_string())
    })
}

/// The system part of the package's name.
pub fn system() -> Result<&'static str, String> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Ok("windows-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok("linux-x64")
    } else {
        Err("Litebrisk IDE is packaged for Windows x64 and Linux x64 only".into())
    }
}

/// Cargo's target folder: `CARGO_TARGET_DIR` (relative to `root` if relative) or `target`.
pub fn target_dir(root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => root.join(dir),
        None => root.join("target"),
    }
}

/// The folder and the archive of the package, its contents copied from the repository.
/// Returns the archive's path.
pub fn package(root: &Path, no_build: bool) -> Result<PathBuf, String> {
    let toml = std::fs::read_to_string(root.join("Cargo.toml")).map_err(|e| format!("Cargo.toml: {e}"))?;
    let version = version(&toml).ok_or("no version in Cargo.toml")?;
    if !no_build {
        crate::cargo(&["build", "--release", "-p", "litebrisk-ide"])?;
    }
    let name = format!("litebrisk-ide-{version}-{}", system()?);
    let dist = root.join("dist");
    let dir = dist.join(&name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    let program = crate::fetch::exe("litebrisk-ide");
    copy(&target_dir(root).join("release").join(&program), &dir)?;
    if cfg!(windows) {
        crate::sign(&dir.join(&program))?;
    }
    for f in ["README.md", "LICENSE", "NOTICE"] {
        copy(&root.join(f), &dir)?;
    }
    // The icon of the Linux menu entry (`--install`).
    if !cfg!(windows) {
        copy(&root.join("assets").join("litebrisk-ide.png"), &dir)?;
    }
    // The debugger: debugpy next to the program (lib/debugpy), used when the project's Python
    // has none.
    crate::fetch::debugpy(root)?;
    let lib = dir.join("lib");
    copy_dir(&root.join("vendor").join("debugpy-lib"), &lib)?;
    drop_build_leftovers(&lib.join("debugpy"))?;
    // Code insight: ty and ruff in lib/, used when neither the project interpreter nor PATH
    // has them.
    crate::fetch::tools(root)?;
    let tools = root.join("vendor").join("tools");
    for t in ["ty", "ruff"] {
        copy(&tools.join(crate::fetch::exe(t)), &lib)?;
        copy(&tools.join(format!("{t}.LICENSE.txt")), &lib)?;
    }
    // Licenses of the Rust crates and icons compiled into the program (scripts/third-party-notices.ps1).
    copy(&root.join("THIRD-PARTY-NOTICES.txt"), &dir)?;

    let archive = if cfg!(windows) {
        std::fs::write(
            dir.join("portable"),
            "This file switches Litebrisk IDE to portable mode: settings, database consoles and saved\r\n\
             passwords are kept in the 'data' folder next to litebrisk-ide.exe instead of\r\n\
             %USERPROFILE%\\Litebrisk IDE. Delete this file to use %USERPROFILE%\\Litebrisk IDE.\r\n",
        )
        .map_err(|e| format!("cannot write the portable marker: {e}"))?;
        let zip = dist.join(format!("{name}.zip"));
        remove_file(&zip)?;
        write_zip(&dir, &name, &zip)?;
        zip
    } else {
        let tgz = dist.join(format!("{name}.tar.gz"));
        remove_file(&tgz)?;
        write_tar_gz(&dist, &name, &tgz)?;
        tgz
    };
    crate::sign_update(&archive, &version)?;
    Ok(archive)
}

/// Takes out what debugpy's wheel has from its own build and never reads: debug symbols and the C
/// that Cython made. They were a twelfth of the zip.
fn drop_build_leftovers(debugpy: &Path) -> Result<(), String> {
    let mut list = Vec::new();
    files(debugpy, "", &mut list)?;
    let unused = |p: &PathBuf| p.extension().is_some_and(|e| e == "pdb" || e == "c");
    list.iter().map(|(_, p)| p).filter(|p| unused(p)).try_for_each(|p| remove_file(p))
}

fn remove_file(p: &Path) -> Result<(), String> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("cannot remove {}: {e}", p.display())),
        _ => Ok(()),
    }
}

/// `dist/<top>` as a gzipped tar with the system's `tar`: owned by root in the archive, so
/// unpacking gives the user's own files whoever built it.
fn write_tar_gz(dist: &Path, top: &str, out: &Path) -> Result<(), String> {
    let status = platform::process::command("tar")
        .args(["--owner=0", "--group=0", "--numeric-owner", "--sort=name", "-czf"])
        .arg(out)
        .arg("-C")
        .arg(dist)
        .arg(top)
        .status()
        .map_err(|e| format!("cannot run tar: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("tar could not write {}", out.display()))
    }
}

fn copy(file: &Path, into: &Path) -> Result<(), String> {
    let name = file.file_name().ok_or_else(|| format!("{} has no file name", file.display()))?;
    std::fs::copy(file, into.join(name)).map(|_| ()).map_err(|e| format!("cannot copy {}: {e}", file.display()))
}

/// `from` as `to`, with everything in it.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    for e in std::fs::read_dir(from).map_err(|e| format!("cannot read {}: {e}", from.display()))? {
        let e = e.map_err(|e| format!("cannot read {}: {e}", from.display()))?;
        let path = e.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&path, to.join(e.file_name())).map_err(|err| format!("cannot copy {}: {err}", path.display()))?;
        }
    }
    Ok(())
}

/// Every file under `dir`, as paths relative to it with `/` between the parts.
fn files(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = format!("{prefix}{}", e.file_name().to_string_lossy());
        if e.path().is_dir() {
            files(&e.path(), &format!("{name}/"), out)?;
        } else {
            out.push((name, e.path()));
        }
    }
    Ok(())
}

/// `dir` as `zip`, its files under `top/`, deflated as far as it goes.
fn write_zip(dir: &Path, top: &str, zip: &Path) -> Result<(), String> {
    let mut list = Vec::new();
    files(dir, &format!("{top}/"), &mut list)?;
    let file = std::fs::File::create(zip).map_err(|e| format!("cannot create {}: {e}", zip.display()))?;
    let mut w = zip::ZipWriter::new(file);
    for (name, path) in list {
        let data = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(9));
        if let Some(t) = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok()).and_then(dos_time) {
            options = options.last_modified_time(t);
        }
        w.start_file(name.as_str(), options).map_err(|e| format!("zip {name}: {e}"))?;
        w.write_all(&data).map_err(|e| format!("zip {name}: {e}"))?;
    }
    w.finish().map_err(|e| format!("cannot finish {}: {e}", zip.display()))?;
    Ok(())
}

/// A file time as the zip format stores it (UTC: the format has no time zone).
fn dos_time(t: std::time::SystemTime) -> Option<zip::DateTime> {
    let secs = t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    let (y, m, d) = civil_from_days(days);
    zip::DateTime::from_date_and_time(u16::try_from(y).ok()?, m, d, (rest / 3600) as u8, (rest / 60 % 60) as u8, (rest % 60) as u8).ok()
}

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar.
fn civil_from_days(z: i64) -> (i64, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_version() {
        let toml = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.3.0\"\nedition = \"2021\"\n[dependencies]\nx = { version = \"1\" }\n";
        assert_eq!(version(toml).as_deref(), Some("0.3.0"));
        assert_eq!(version("  version = \"9\"\n").as_deref(), None);
    }

    #[test]
    fn calendar_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_418), (2025, 11, 26));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn zip_holds_every_file_under_the_top_folder() {
        let tmp = std::env::temp_dir().join(format!("litebrisk-xtask-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dir = tmp.join("pkg");
        std::fs::create_dir_all(dir.join("lib").join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "aaaa").unwrap();
        std::fs::write(dir.join("lib").join("sub").join("b.py"), "print(1)\n").unwrap();
        let zip_path = tmp.join("pkg.zip");
        write_zip(&dir, "Top", &zip_path).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<(String, u64)> = (0..z.len()).map(|i| z.by_index(i).map(|f| (f.name().to_string(), f.size())).unwrap()).collect();
        names.sort();
        assert_eq!(names, [("Top/a.txt".to_string(), 4), ("Top/lib/sub/b.py".to_string(), 9)]);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
