//! polkit: `pkexec`, which asks for the password in the desktop's own window.

use super::{Refusal, Rights};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Not `pkexec` found on `PATH`: a program of that name from elsewhere would be asked to run
/// the command, and could show a password window of its own.
fn pkexec() -> Option<PathBuf> {
    ["/usr/bin/pkexec", "/bin/pkexec", "/run/wrappers/bin/pkexec"].into_iter().map(PathBuf::from).find(|p| p.is_file())
}

pub fn available() -> bool {
    pkexec().is_some()
}

pub fn create_private(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(p)
}

/// A link is refused, and a pipe or device does not make it wait.
pub fn open(p: &Path, write: bool) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(write).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY).open(p)
}

/// The path of an open file, with every link on the way resolved.
pub fn path_of(f: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()
}

/// Whether `target` is the resolved path `real` as it is spelled. `fs::same_path` would follow the
/// links in `target`, which are what this is to find.
pub fn same_name(real: &Path, target: &Path) -> bool {
    real == target
}

/// Runs `exe` and waits for its exit code. pkexec ends with 126 when the user closed its
/// window and 127 when the rights were not given; [`Refusal`] has the same numbers.
pub fn run(exe: &Path, args: &[OsString], rights: Rights) -> Result<i32, Refusal> {
    let mut cmd = match rights {
        Rights::Own => crate::process::command(exe),
        Rights::Administrator => {
            let mut c = crate::process::command(pkexec().ok_or(Refusal::Unavailable)?);
            c.arg(exe);
            c
        }
    };
    let status = cmd.args(args).stdin(std::process::Stdio::null()).status().map_err(|_| Refusal::Io)?;
    status.code().ok_or(Refusal::Io)
}

#[cfg(test)]
pub fn test_link(to: &Path, link: &Path, _dir: bool) -> bool {
    std::os::unix::fs::symlink(to, link).is_ok()
}
