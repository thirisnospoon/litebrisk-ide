//! Workspace trust. A project folder can carry executables and configuration that run code:
//! `node_modules` tools (Biome, TypeScript, ESLint and its config, Prettier and its config),
//! ruff and ty in a committed virtual environment, a `run.json` that names an interpreter or a
//! Before launch command, a `.git/config` with hooks or an fsmonitor. Until the user trusts the
//! folder, Litebrisk IDE runs in restricted mode: tool finders skip everything the project provides
//! (PATH, bundled and downloaded tools still work) and actions that start the project's code
//! ask first.
//!
//! One window is one process, so restricted mode is a process-wide switch, set when the window
//! opens its project. The list of trusted folders lives in Litebrisk IDE's settings folder, never in
//! the project.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static RESTRICTED: AtomicBool = AtomicBool::new(false);

/// Whether this window's project is not trusted: nothing it provides may run.
pub fn restricted() -> bool {
    RESTRICTED.load(Ordering::Relaxed)
}

pub fn set_restricted(on: bool) {
    RESTRICTED.store(on, Ordering::Relaxed);
}

fn store() -> PathBuf {
    crate::dirs::config_dir().join("trusted-projects.json")
}

/// How a folder is compared: separators unified, no trailing separator, case-folded on
/// Windows.
fn key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/');
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

/// One trusted folder. A plain entry trusts the folder and everything under it; an exact
/// one only the folder itself (migrated recent projects, and broad folders such as home). A
/// denied one is not trusted although a folder above it is (a stranger's code in a copy
/// beside the project), until it is trusted by itself.
#[derive(Clone, Debug, Default, PartialEq)]
struct Entry {
    key: String,
    exact: bool,
    denied: bool,
}

/// The store is a JSON array: a string is a folder trusted with its subfolders,
/// `{"path": ..., "exact": true}` a folder trusted alone, `{"untrusted": ...}` one that
/// is not trusted with the folder above it (a version that does not know it skips it).
fn load(file: &Path) -> Option<Vec<Entry>> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    Some(
        v.as_array()?
            .iter()
            .filter_map(|e| match e {
                serde_json::Value::String(s) => Some(Entry { key: s.clone(), ..Default::default() }),
                serde_json::Value::Object(o) => {
                    if let Some(k) = o.get("untrusted").and_then(serde_json::Value::as_str) {
                        return Some(Entry { key: k.to_string(), denied: true, ..Default::default() });
                    }
                    Some(Entry { key: o.get("path")?.as_str()?.to_string(), exact: o.get("exact").and_then(serde_json::Value::as_bool).unwrap_or(false), denied: false })
                }
                _ => None,
            })
            .collect(),
    )
}

fn save(file: &Path, list: &[Entry]) -> std::io::Result<()> {
    let json: Vec<serde_json::Value> = list
        .iter()
        .map(|e| match e {
            Entry { denied: true, .. } => serde_json::json!({ "untrusted": e.key }),
            Entry { exact: true, .. } => serde_json::json!({ "path": e.key, "exact": true }),
            _ => serde_json::Value::String(e.key.clone()),
        })
        .collect();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&json).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, file)
}

/// Folders that hold far more than one project, as keys: the home folder and the folder
/// above it, Desktop, Documents, Downloads, the temporary folder and Litebrisk IDE's own folder.
fn special_folders() -> Vec<String> {
    let mut v = Vec::new();
    if let Some(h) = crate::dirs::home() {
        v.push(key(&h));
        if let Some(parent) = h.parent() {
            v.push(key(parent));
        }
    }
    v.extend(crate::dirs::user_folders().iter().map(|p| key(p)));
    v.push(key(&std::env::temp_dir()));
    if let Some(dir) = install_dir() {
        v.push(key(&dir));
    }
    v
}

fn install_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Whether `k` is the file system root, a drive root (`c:`), a share root (`//host/share`)
/// or one of `special`: a folder that is never trusted with its subfolders.
fn broad(k: &str, special: &[String]) -> bool {
    let drive = k.len() == 2 && k.as_bytes()[0].is_ascii_alphabetic() && k.as_bytes()[1] == b':';
    let share = k.strip_prefix("//").is_some_and(|rest| rest.split('/').filter(|c| !c.is_empty()).count() <= 2);
    k.is_empty() || drive || share || special.iter().any(|s| s == k)
}

/// Whether the folder `k` is `dir` or inside it.
fn under(k: &str, dir: &str) -> bool {
    !dir.is_empty() && (k == dir || k.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')))
}

/// Whether `root` is trusted by the list in `file`: named exactly, or under a folder
/// trusted with its subfolders. A broad folder (`special`, a drive root) trusts only itself,
/// whatever the store says.
fn trusted_in(file: &Path, root: &Path, special: &[String]) -> bool {
    let k = key(root);
    let list = load(file).unwrap_or_default();
    // Of the folders above a denied one none counts.
    let denied = list.iter().filter(|e| e.denied && under(&k, &e.key)).map(|e| e.key.len()).max().unwrap_or(0);
    list.iter().filter(|e| !e.denied && e.key.len() > denied).any(|e| k == e.key || (!e.exact && !broad(&e.key, special) && under(&k, &e.key)))
}

/// Forgets what was decided for `root` and the folders in it; `deny`: and does not trust it,
/// whatever is above it.
fn reset_in(file: &Path, root: &Path, deny: bool) -> std::io::Result<()> {
    let k = key(root);
    let mut list = load(file).unwrap_or_default();
    let before = list.clone();
    list.retain(|e| !under(&e.key, &k));
    if deny {
        list.push(Entry { key: k, denied: true, ..Default::default() });
    }
    if list == before { Ok(()) } else { save(file, &list) }
}

/// Adds folders to the list in `file`, each with whether it is trusted alone.
fn add_in(file: &Path, roots: &[(&Path, bool)]) -> std::io::Result<()> {
    let mut list = load(file).unwrap_or_default();
    for (r, exact) in roots {
        let k = key(r);
        if k.is_empty() {
            continue;
        }
        match list.iter_mut().find(|e| e.key == k) {
            // Trusting a folder with its subfolders widens an exact entry.
            Some(e) => *e = Entry { exact: *exact && (e.exact || e.denied), denied: false, key: k },
            None => list.push(Entry { key: k, exact: *exact, ..Default::default() }),
        }
    }
    save(file, &list)
}

pub fn is_trusted(root: &Path) -> bool {
    trusted_in(&store(), root, &special_folders())
}

/// Trust `root` and its subfolders. A drive root, the home folder and the like are trusted
/// alone: trusting them must not trust every project under them.
pub fn trust(root: &Path) -> std::io::Result<()> {
    let exact = broad(&key(root), &special_folders());
    add_in(&store(), &[(root, exact)])
}

/// `root` holds code that came from someone else: it is not trusted even if a folder above it
/// is, and even if a folder of that name was trusted before. [`trust`] lifts it.
pub fn deny(root: &Path) -> std::io::Result<()> {
    reset_in(&store(), root, true)
}

/// Forgets `root`, which is no more: a later folder of that name is asked about.
pub fn forget(root: &Path) -> std::io::Result<()> {
    reset_in(&store(), root, false)
}

/// The first time a version with trust runs, the projects the user already worked in are
/// trusted: they were opened before Litebrisk IDE asked. Later projects are asked about.
///
/// Each is trusted alone, not with its subfolders. Broad folders are skipped: an old start
/// opened the home folder, so the recent list often holds it, and trusting it would trust
/// everything the user has. So are folders under the temporary folder and Litebrisk IDE's own.
pub fn migrate(known: &[PathBuf]) {
    let file = store();
    if file.exists() {
        return;
    }
    let special = special_folders();
    let inside: Vec<String> = [Some(std::env::temp_dir()), install_dir()].into_iter().flatten().map(|p| key(&p)).collect();
    let _ = add_in(&file, &migrated(known, &special, &inside));
}

/// The recent projects migration trusts, each alone: not broad, not under `inside`.
fn migrated<'a>(known: &'a [PathBuf], special: &[String], inside: &[String]) -> Vec<(&'a Path, bool)> {
    known
        .iter()
        .filter(|p| {
            let k = key(p);
            !broad(&k, special) && !inside.iter().any(|d| under(&k, d))
        })
        .map(|p| (p.as_path(), true))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("litebrisk-trust-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn trusted_folders_and_their_subfolders() {
        let dir = temp("sub");
        let file = dir.join("trusted.json");
        assert!(!trusted_in(&file, Path::new("/work/app"), &[]));
        add_in(&file, &[(Path::new("/work/app/"), false)]).unwrap();
        assert!(trusted_in(&file, Path::new("/work/app"), &[]));
        assert!(trusted_in(&file, Path::new("/work/app/sub"), &[]));
        assert!(!trusted_in(&file, Path::new("/work/app2"), &[]));
        assert!(!trusted_in(&file, Path::new("/work"), &[]));
        add_in(&file, &[(Path::new("/work/app"), false)]).unwrap();
        assert_eq!(load(&file).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exact_entries_trust_only_the_folder() {
        let dir = temp("exact");
        let file = dir.join("trusted.json");
        add_in(&file, &[(Path::new("/work/app"), true)]).unwrap();
        assert!(trusted_in(&file, Path::new("/work/app"), &[]));
        assert!(!trusted_in(&file, Path::new("/work/app/sub"), &[]));
        // The mark is kept in the store.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"exact\": true"), "{text}");
        // Trusting it with its subfolders widens it.
        add_in(&file, &[(Path::new("/work/app"), false)]).unwrap();
        assert!(trusted_in(&file, Path::new("/work/app/sub"), &[]));
        assert_eq!(load(&file).unwrap(), vec![Entry { key: "/work/app".into(), ..Default::default() }]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_denied_folder_under_a_trusted_one() {
        let dir = temp("denied");
        let file = dir.join("trusted.json");
        let copy = Path::new("/work/app-pr-7");
        add_in(&file, &[(Path::new("/work"), false), (copy, false), (Path::new("/work/app-pr-7/sub"), true)]).unwrap();
        reset_in(&file, copy, true).unwrap();
        assert!(!trusted_in(&file, copy, &[]));
        assert!(!trusted_in(&file, Path::new("/work/app-pr-7/sub"), &[]));
        assert!(trusted_in(&file, Path::new("/work/app-pr-70"), &[]));
        // Trusted by the user after all.
        add_in(&file, &[(copy, false)]).unwrap();
        assert!(trusted_in(&file, Path::new("/work/app-pr-7/sub"), &[]));
        reset_in(&file, copy, true).unwrap();
        assert!(!trusted_in(&file, copy, &[]));
        // Forgotten with the folder.
        reset_in(&file, copy, false).unwrap();
        assert_eq!(load(&file).unwrap(), vec![Entry { key: "/work".into(), ..Default::default() }]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broad_folders_never_trust_their_subfolders() {
        let dir = temp("broad");
        let file = dir.join("trusted.json");
        let special = vec![key(Path::new("/home/me"))];
        // A store written before broad folders were known: plain entries for home and roots.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&file, r#"["/home/me", "c:", "//host/share", "/work"]"#).unwrap();
        assert!(trusted_in(&file, Path::new("/home/me"), &special));
        assert!(!trusted_in(&file, Path::new("/home/me/Downloads/evil"), &special));
        assert!(!trusted_in(&file, Path::new("c:/evil"), &special));
        assert!(!trusted_in(&file, Path::new("//host/share/evil"), &special));
        assert!(trusted_in(&file, Path::new("/work/app"), &special));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_broad() {
        let special = vec!["/home/me".to_string()];
        for k in ["", "c:", "D:", "//host", "//host/share", "/home/me"] {
            assert!(broad(k, &special), "{k}");
        }
        for k in ["c:/work", "//host/share/x", "/home/me/app", "/home"] {
            assert!(!broad(k, &special), "{k}");
        }
        if cfg!(windows) {
            assert!(broad(&key(Path::new(r"C:\")), &[]));
        }
        assert!(broad(&key(Path::new("/")), &[]));
    }

    #[test]
    fn migration_skips_broad_folders_and_trusts_the_rest_alone() {
        let special: Vec<String> = ["/home/me", "/home", "/home/me/Downloads", "/tmp"].iter().map(|s| key(Path::new(s))).collect();
        let inside = vec!["/tmp".to_string(), "/opt/litebrisk".to_string()];
        let known: Vec<PathBuf> = ["/home/me", "/", "/home", "/home/me/Downloads", "/tmp/smoke-1", "/opt/litebrisk", "/home/me/work/app", "/srv/site"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let got: Vec<(String, bool)> = migrated(&known, &special, &inside).into_iter().map(|(p, e)| (key(p), e)).collect();
        assert_eq!(got, vec![("/home/me/work/app".to_string(), true), ("/srv/site".to_string(), true)]);
        if cfg!(windows) {
            let known = vec![PathBuf::from(r"C:\"), PathBuf::from(r"D:\work")];
            let got: Vec<String> = migrated(&known, &[], &[]).into_iter().map(|(p, _)| key(p)).collect();
            assert_eq!(got, vec!["d:/work".to_string()]);
        }
    }
}
