//! A Unix socket per window, `$XDG_RUNTIME_DIR/litebrisk-ide/<pid>.sock` (or `/tmp/litebrisk-ide-<uid>/`
//! when there is no runtime folder). The folder is the user's own with mode 0700, so only this
//! user can connect.

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

fn dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d).join(crate::dirs::DIR_NAME),
        // SAFETY: getuid has no preconditions and cannot fail.
        None => std::env::temp_dir().join(format!("{}-{}", crate::dirs::DIR_NAME, unsafe { libc::getuid() })),
    }
}

fn socket(pid: u32) -> PathBuf {
    dir().join(format!("{pid}.sock"))
}

/// The socket folder, made 0700 and refused when someone else owns it (a shared `/tmp`).
fn private_dir() -> Option<PathBuf> {
    let d = dir();
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d);
    let meta = std::fs::symlink_metadata(&d).ok()?;
    use std::os::unix::fs::MetadataExt;
    // SAFETY: as above.
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        return None;
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    Some(d)
}

pub fn serve(pid: u32, on: impl Fn(String) + Send + 'static) {
    if private_dir().is_none() {
        return;
    }
    let path = socket(pid);
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    let _ = std::thread::Builder::new().name("instance-socket".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut msg = Vec::new();
            let _ = stream.take(64 * 1024).read_to_end(&mut msg);
            on(String::from_utf8_lossy(&msg).into_owned());
        }
    });
}

pub fn alive(pid: u32) -> bool {
    std::path::Path::new("/proc").join(pid.to_string()).exists() || socket(pid).exists() && UnixStream::connect(socket(pid)).is_ok()
}

pub fn send(pid: u32, msg: &str) -> bool {
    match UnixStream::connect(socket(pid)) {
        Ok(mut s) => s.write_all(msg.as_bytes()).is_ok(),
        Err(_) => false,
    }
}
