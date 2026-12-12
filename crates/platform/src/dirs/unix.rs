use super::Env;
use std::path::PathBuf;

/// `~/Library/Application Support/Litebrisk IDE` on macOS. Elsewhere `None`: the caller uses
/// the XDG folder.
pub fn config_dir(env: Env) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return env("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support").join(super::NAME));
    }
    None
}

/// Where Brisk, the old name, kept its settings.
pub fn old_config_dir(env: Env) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return env("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support").join("Brisk"));
    }
    if let Some(x) = env("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(x).join("brisk"));
    }
    env("HOME").map(|h| PathBuf::from(h).join(".config").join("brisk"))
}

/// The per-user cache folder: `$XDG_CACHE_HOME/litebrisk-ide` (`~/.cache/litebrisk-ide`).
pub fn cache_dir(env: Env) -> Option<PathBuf> {
    if let Some(x) = env("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(x).join(super::DIR_NAME));
    }
    env("HOME").map(|h| PathBuf::from(h).join(".cache").join(super::DIR_NAME))
}

pub fn roaming_app_data(_: Env) -> Option<PathBuf> {
    None
}

pub fn home(env: Env) -> Option<PathBuf> {
    super::non_empty(env, "HOME")
}

/// `$XDG_DATA_HOME` (`~/.local/share`).
pub fn data_home(env: Env) -> Option<PathBuf> {
    super::non_empty(env, "XDG_DATA_HOME").or_else(|| home(env).map(|h| h.join(".local").join("share")))
}

/// The root, and the folders removable drives and other disks are mounted in.
pub fn roots() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/")];
    let user = std::env::var("USER").unwrap_or_default();
    for base in [format!("/media/{user}"), format!("/run/media/{user}"), "/mnt".into()] {
        let mut more: Vec<PathBuf> = std::fs::read_dir(&base).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        more.sort();
        v.extend(more);
    }
    v
}

/// Desktop, Documents and Downloads where `~/.config/user-dirs.dirs` puts them (named in the
/// user's language).
pub fn known_user_folders() -> Vec<PathBuf> {
    let Some(home) = home(&|k| std::env::var_os(k)) else { return Vec::new() };
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    user_dirs(&text, &home)
}

/// The desktop folder: `XDG_DESKTOP_DIR`, else `~/Desktop`.
pub fn desktop_dir() -> Option<PathBuf> {
    let home = home(&|k| std::env::var_os(k))?;
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    Some(user_dirs(&text, &home).into_iter().next().filter(|_| text.contains("XDG_DESKTOP_DIR")).unwrap_or_else(|| home.join("Desktop")))
}

/// The `XDG_DESKTOP_DIR`, `XDG_DOCUMENTS_DIR` and `XDG_DOWNLOAD_DIR` lines of `user-dirs.dirs`.
fn user_dirs(text: &str, home: &std::path::Path) -> Vec<PathBuf> {
    ["XDG_DESKTOP_DIR", "XDG_DOCUMENTS_DIR", "XDG_DOWNLOAD_DIR"]
        .iter()
        .filter_map(|key| {
            let v = text.lines().find_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix('='))?;
            let v = v.trim().trim_matches('"');
            let p = match v.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(v),
            };
            (p != home && p.is_absolute()).then_some(p)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn user_dirs_are_read_in_any_language() {
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Рабочий стол\"\nXDG_DOWNLOAD_DIR=\"$HOME/Загрузки\"\nXDG_DOCUMENTS_DIR=\"$HOME/\"\n";
        let home = std::path::Path::new("/home/u");
        assert_eq!(super::user_dirs(text, home), [home.join("Рабочий стол"), home.join("Загрузки")]);
    }
}
