//! A per-user install on Linux, as the freedesktop.org specifications describe it: the files
//! in `$XDG_DATA_HOME/litebrisk-ide` (`~/.local/share/litebrisk-ide`), a menu entry
//! (`applications/litebrisk-ide.desktop`) with the icon and the file types it opens, the
//! `litebrisk-ide` command as a link in `~/.local/bin`. Nothing needs root. What was set up is
//! recorded in `install.json` in the install folder.

use super::{Installed, Options};
use std::path::{Path, PathBuf};

const EXE: &str = "litebrisk-ide";
const RECORD: &str = "install.json";
const DESKTOP_FILE: &str = "litebrisk-ide.desktop";

fn data_home() -> Option<PathBuf> {
    crate::dirs::data_home()
}

pub fn default_dir() -> Option<PathBuf> {
    data_home().map(|d| d.join(crate::dirs::DIR_NAME))
}

fn menu_entry() -> Option<PathBuf> {
    data_home().map(|d| d.join("applications").join(DESKTOP_FILE))
}

fn icon() -> Option<PathBuf> {
    data_home().map(|d| d.join("icons/hicolor/256x256/apps/litebrisk-ide.png"))
}

fn command_link() -> Option<PathBuf> {
    crate::dirs::home().map(|h| h.join(".local/bin").join(EXE))
}

fn desktop_entry() -> Option<PathBuf> {
    crate::dirs::sys::desktop_dir().map(|d| d.join(DESKTOP_FILE))
}

pub fn installed() -> Option<Installed> {
    let dir = default_dir()?;
    if !dir.join(EXE).is_file() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(RECORD)).ok()?).ok()?;
    let def = Options::default();
    let flag = |k: &str, d: bool| v.get(k).and_then(|b| b.as_bool()).unwrap_or(d);
    let options = Options {
        start_menu: flag("menu", def.start_menu),
        desktop: flag("desktop", def.desktop),
        path: flag("path", def.path),
        context_menu: flag("folders", def.context_menu),
        file_types: v
            .get("fileTypes")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or(def.file_types),
    };
    Some(Installed { dir, version: v.get("version").and_then(|s| s.as_str()).unwrap_or_default().to_string(), options })
}

fn write_record(dir: &Path, version: &str, o: &Options) -> Result<(), String> {
    let v = serde_json::json!({
        "version": version,
        "menu": o.start_menu,
        "desktop": o.desktop,
        "path": o.path,
        "folders": o.context_menu,
        "fileTypes": o.file_types,
    });
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())? + "\n";
    crate::fs::write_atomic(&dir.join(RECORD), text.as_bytes()).map_err(|e| format!("cannot write {}: {e}", dir.join(RECORD).display()))
}

/// The MIME types of the extensions the user picked, as shared-mime-info names them.
fn mime_types(exts: &[String], folders: bool) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = Vec::new();
    for e in exts {
        let m: &[&str] = match e.as_str() {
            "py" | "pyi" => &["text/x-python", "text/x-python3"],
            "ipynb" => &["application/x-ipynb+json"],
            "js" | "mjs" | "cjs" => &["text/javascript", "application/javascript"],
            "jsx" => &["text/jsx"],
            "ts" => &["application/typescript", "text/x-typescript"],
            "tsx" => &["text/x-tsx"],
            "json" | "jsonc" => &["application/json"],
            "html" => &["text/html"],
            "css" => &["text/css"],
            "scss" => &["text/x-scss"],
            "less" => &["text/x-less"],
            "vue" => &["text/x-vue"],
            "md" => &["text/markdown", "text/x-markdown"],
            "toml" => &["application/toml"],
            "yaml" | "yml" => &["application/yaml", "application/x-yaml"],
            "xml" => &["application/xml", "text/xml"],
            "sql" => &["application/sql", "text/x-sql"],
            "ini" | "cfg" => &["text/x-ini"],
            "txt" => &["text/plain"],
            "log" => &["text/x-log"],
            "sh" => &["application/x-shellscript"],
            "bat" => &["application/x-bat"],
            "csv" => &["text/csv"],
            _ => &[],
        };
        for t in m {
            if !v.contains(t) {
                v.push(t);
            }
        }
    }
    if folders {
        v.push("inode/directory");
    }
    v
}

/// The menu entry. `%F` takes files and folders alike.
fn desktop_file(exe: &Path, icon: &Path, o: &Options) -> String {
    let mimes = mime_types(&o.file_types, o.context_menu);
    let mut s = String::from("[Desktop Entry]\nType=Application\nName=Litebrisk IDE\nGenericName=Python IDE\n");
    s.push_str("Comment=A fast, light Python IDE with a familiar workflow\n");
    s.push_str(&format!("Exec=\"{}\" %F\n", exe.display()));
    s.push_str(&format!("Icon={}\n", icon.display()));
    s.push_str("Terminal=false\nCategories=Development;IDE;\nStartupWMClass=litebrisk-ide\nStartupNotify=true\n");
    s.push_str("Keywords=python;ide;editor;code;\n");
    if !mimes.is_empty() {
        s.push_str(&format!("MimeType={};\n", mimes.join(";")));
    }
    s
}

fn write_file(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
    }
    crate::fs::write_atomic(path, text.as_bytes()).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|e| format!("cannot set permissions on {}: {e}", path.display()))
}

fn remove(path: Option<PathBuf>, errors: &mut Vec<String>) {
    if let Some(p) = path {
        match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => errors.push(format!("{}: {e}", p.display())),
            _ => {}
        }
    }
}

/// Tells the desktop the menu changed (both tools are optional).
fn refresh_menus() {
    if let Some(apps) = data_home().map(|d| d.join("applications")) {
        let _ = crate::process::command("update-desktop-database").arg(&apps).status();
    }
    if let Some(icons) = data_home().map(|d| d.join("icons/hicolor")) {
        let _ = crate::process::command("gtk-update-icon-cache").args(["-f", "-t"]).arg(&icons).status();
    }
}

pub fn register(dir: &Path, version: &str, o: &Options, _size_kb: u64) -> Result<(), String> {
    let exe = dir.join(EXE);
    if !exe.is_file() {
        return Err(format!("{} is missing", exe.display()));
    }
    let mut errors = Vec::new();
    let icon_path = icon().ok_or("no home folder")?;
    if let Some(d) = icon_path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::copy(dir.join("litebrisk-ide.png"), &icon_path) {
        errors.push(format!("icon: {e}"));
    }
    let entry = desktop_file(&exe, &icon_path, o);
    if o.start_menu {
        if let Err(e) = write_file(&menu_entry().ok_or("no home folder")?, &entry, 0o644) {
            errors.push(e);
        }
    } else {
        remove(menu_entry(), &mut errors);
    }
    match desktop_entry() {
        Some(p) if o.desktop => {
            if let Err(e) = write_file(&p, &entry, 0o755) {
                errors.push(e);
            }
            // GNOME asks before running a launcher from the desktop unless it is marked trusted.
            let _ = crate::process::command("gio").args(["set"]).arg(&p).args(["metadata::trusted", "true"]).status();
        }
        p => remove(p, &mut errors),
    }
    if let Some(link) = command_link() {
        let _ = std::fs::remove_file(&link);
        if o.path {
            if let Some(d) = link.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if let Err(e) = std::os::unix::fs::symlink(&exe, &link) {
                errors.push(format!("{}: {e}", link.display()));
            }
        }
    }
    write_record(dir, version, o)?;
    refresh_menus();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub fn set_version(version: &str) -> Result<(), String> {
    let i = installed().ok_or("Litebrisk IDE is not installed")?;
    write_record(&i.dir, version, &i.options)
}

pub fn unregister() -> Result<(), String> {
    let mut errors = Vec::new();
    remove(menu_entry(), &mut errors);
    remove(desktop_entry(), &mut errors);
    remove(icon(), &mut errors);
    // The link only when it is ours.
    if let Some(link) = command_link() {
        if std::fs::read_link(&link).is_ok_and(|t| t.ends_with(EXE) && default_dir().is_some_and(|d| t.starts_with(d))) {
            remove(Some(link), &mut errors);
        }
    }
    if let Some(d) = default_dir() {
        remove(Some(d.join(RECORD)), &mut errors);
    }
    refresh_menus();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// A running program's file can be deleted here: nothing waits for a restart.
pub fn delete_on_reboot(_: &Path) -> bool {
    false
}

pub fn exe_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

pub fn set_manifest(_: &Path, _: &str) -> Result<(), String> {
    Err("application manifests exist only on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_entry_lists_the_picked_types() {
        let o = Options { file_types: vec!["py".into(), "md".into(), "ps1".into()], context_menu: true, ..Options::default() };
        let s = desktop_file(Path::new("/home/u/.local/share/litebrisk-ide/litebrisk-ide"), Path::new("/i.png"), &o);
        assert!(s.contains("Exec=\"/home/u/.local/share/litebrisk-ide/litebrisk-ide\" %F\n"), "{s}");
        assert!(s.contains("MimeType=text/x-python;text/x-python3;text/markdown;text/x-markdown;inode/directory;\n"), "{s}");
    }
}
