//! The trash follows the freedesktop.org Trash specification, as file managers do: the home
//! trash (`$XDG_DATA_HOME/Trash`) for files on the home folder's file system, else
//! `<mount point>/.Trash-<uid>` of the file's own.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// A rename is already atomic here; the caller copies the permissions and renames.
pub fn replace_file(_: &Path, _: &Path) -> bool {
    false
}

pub fn to_trash(p: &Path) -> std::io::Result<()> {
    let p = std::path::absolute(p)?;
    let dev = std::fs::symlink_metadata(&p)?.dev();
    let home_trash = crate::dirs::data_home().map(|d| d.join("Trash"));
    let trash = match home_trash {
        Some(t) if same_device(&t, dev) => t,
        // SAFETY: getuid has no preconditions and cannot fail.
        _ => mount_point(&p, dev).join(format!(".Trash-{}", unsafe { libc::getuid() })),
    };
    trash_into(&trash, &p)
}

/// Whether `dir` (or its nearest existing parent) is on device `dev`.
fn same_device(dir: &Path, dev: u64) -> bool {
    dir.ancestors().find_map(|d| std::fs::metadata(d).ok()).is_some_and(|m| m.dev() == dev)
}

/// The top folder of the file system `p` is on.
fn mount_point(p: &Path, dev: u64) -> PathBuf {
    let mut top = p;
    while let Some(up) = top.parent() {
        if std::fs::metadata(up).map(|m| m.dev()).ok() != Some(dev) {
            break;
        }
        top = up;
    }
    top.to_path_buf()
}

fn trash_into(trash: &Path, p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let (files, info) = (trash.join("files"), trash.join("info"));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&files)?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&info)?;
    let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    // The .trashinfo file is made first and exclusively: it reserves the name.
    for k in 0..10_000u32 {
        let name = if k == 0 { base.clone() } else { format!("{base}.{k}") };
        let info_path = info.join(format!("{name}.trashinfo"));
        let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&info_path) else { continue };
        let text = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", escape(p), now_local());
        if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| std::fs::rename(p, files.join(&name))) {
            let _ = std::fs::remove_file(&info_path);
            return Err(e);
        }
        return Ok(());
    }
    Err(std::io::Error::other("the trash has no free name"))
}

/// The path as the specification stores it: percent-encoded, `/` kept.
fn escape(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Local time as `YYYY-MM-DDThh:mm:ss`.
fn now_local() -> String {
    // SAFETY: `t` and `tm` are valid for the calls; localtime_r is the thread-safe form.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

/// The same file when both resolve to it (links followed); else the same spelling.
pub fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// A dot name is what hides a file here.
pub fn hide(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_keeps_the_file_and_where_it_was() {
        let d = std::env::temp_dir().join(format!("litebrisk-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let trash = d.join("Trash");
        for _ in 0..2 {
            let f = d.join("a b.txt");
            std::fs::write(&f, "x").unwrap();
            trash_into(&trash, &f).unwrap();
            assert!(!f.exists());
        }
        assert!(trash.join("files/a b.txt").is_file() && trash.join("files/a b.txt.1").is_file());
        let info = std::fs::read_to_string(trash.join("info/a b.txt.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=") && info.contains("a%20b.txt\nDeletionDate=20"), "{info}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
