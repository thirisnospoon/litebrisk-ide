//! The bundled tools, downloaded from PyPI with pip into `vendor/`: ty and ruff (the wheel for
//! the target system) into `vendor/tools`, debugpy (pure Python) into `vendor/debugpy-lib`.
//! Development builds find them there, and the package copies them into `lib/`. Each tool's
//! license from its wheel is kept next to it as `<name>.LICENSE.txt`. Nothing is downloaded
//! when the wanted version is already there.

use std::io::Read;
use std::path::{Path, PathBuf};

pub const TY: &str = "0.0.105";
pub const RUFF: &str = "0.17.5";
pub const DEBUGPY: &str = "1.8.22";

/// The executable's name on the target system.
pub fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// pip's `--platform` for this system's wheels.
fn wheel_platform() -> Result<&'static str, String> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Ok("win_amd64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Ok("manylinux2014_x86_64")
    } else {
        Err("no bundled tools for this system".into())
    }
}

fn python() -> std::process::Command {
    if cfg!(windows) {
        let mut c = platform::process::command("py");
        c.arg("-3");
        c
    } else {
        platform::process::command("python3")
    }
}

/// The single wheel `pip download` puts into a fresh folder.
fn download(spec: &str, platform: &str) -> Result<(PathBuf, tempdir::Dir), String> {
    let tmp = tempdir::Dir::new(spec)?;
    let status = python()
        .args(["-m", "pip", "download", spec, "--no-deps", "--only-binary=:all:", "--platform", platform, "-d"])
        .arg(&tmp.0)
        .status()
        .map_err(|e| format!("cannot run Python's pip: {e}"))?;
    if !status.success() {
        return Err(format!("pip download {spec} failed"));
    }
    let wheel = std::fs::read_dir(&tmp.0)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "whl"))
        .ok_or_else(|| format!("pip downloaded no wheel for {spec}"))?;
    Ok((wheel, tmp))
}

fn read_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Result<Vec<u8>, String> {
    let mut f = zip.by_name(name).map_err(|e| format!("{name}: {e}"))?;
    let mut v = Vec::new();
    f.read_to_end(&mut v).map_err(|e| format!("{name}: {e}"))?;
    Ok(v)
}

fn write_exe(path: &Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// ty and ruff in `vendor/tools`.
pub fn tools(root: &Path) -> Result<(), String> {
    let target = root.join("vendor").join("tools");
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    for (name, version) in [("ty", TY), ("ruff", RUFF)] {
        let (exe_path, license, stamp) = (target.join(exe(name)), target.join(format!("{name}.LICENSE.txt")), target.join(format!("{name}.version")));
        if exe_path.is_file() && license.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == version) {
            println!("{name} {version} is already in {}", target.display());
            continue;
        }
        let (wheel, _tmp) = download(&format!("{name}=={version}"), wheel_platform()?)?;
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&wheel).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let names: Vec<String> = zip.file_names().map(str::to_string).collect();
        let want = exe(name);
        let bin = names
            .iter()
            .find(|n| n.contains(".data/scripts/") && n.rsplit('/').next() == Some(want.as_str()))
            .ok_or_else(|| format!("{want} is not in {}", wheel.display()))?;
        let lic = names
            .iter()
            .find(|n| {
                n.contains(".dist-info/")
                    && n.rsplit('/').next().is_some_and(|f| f.starts_with("LICENSE") || f.starts_with("LICENCE") || f.starts_with("COPYING"))
            })
            .ok_or_else(|| format!("no license file in {}", wheel.display()))?;
        let (bin, lic) = (bin.clone(), lic.clone());
        write_exe(&exe_path, &read_entry(&mut zip, &bin)?)?;
        std::fs::write(&license, read_entry(&mut zip, &lic)?).map_err(|e| e.to_string())?;
        std::fs::write(&stamp, format!("{version}\n")).map_err(|e| e.to_string())?;
        println!("{name} {version} -> {}", exe_path.display());
    }
    Ok(())
}

/// debugpy in `vendor/debugpy-lib`.
pub fn debugpy(root: &Path) -> Result<(), String> {
    let target = root.join("vendor").join("debugpy-lib");
    if target.join("debugpy").join("__init__.py").is_file() {
        println!("debugpy is already in {}", target.display());
        return Ok(());
    }
    let (wheel, _tmp) = download(&format!("debugpy=={DEBUGPY}"), "any")?;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&wheel).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    // `enclosed_name` refuses entries that would leave the folder.
    zip.extract(&target).map_err(|e| format!("cannot unpack {}: {e}", wheel.display()))?;
    println!("debugpy {DEBUGPY} -> {}", target.display());
    Ok(())
}

/// A temporary folder removed when dropped.
mod tempdir {
    pub struct Dir(pub std::path::PathBuf);

    impl Dir {
        pub fn new(what: &str) -> Result<Self, String> {
            let safe: String = what.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let d = std::env::temp_dir().join(format!("litebrisk-fetch-{safe}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
            Ok(Dir(d))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
