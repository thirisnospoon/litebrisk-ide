//! WSL interpreters: a Python in a Linux distribution on this machine. They go through the
//! same steps as SSH ones (see [`crate::ssh`]) with `wsl.exe` in place of `ssh`, except that
//! the project is not uploaded: WSL sees Windows' drives, so runs work on the project itself.

use std::path::Path;

/// `wsl://Ubuntu/usr/bin/python3` in `run.json`'s `interpreter`.
pub const SCHEME: &str = "wsl://";

/// What stands for the host of a WSL interpreter everywhere a host goes: `wsl:Ubuntu`.
pub(crate) const HOST: &str = "wsl:";

/// The distributions an interpreter can be in, the default one first. Docker Desktop's own
/// ones have no Python and are not for people.
pub fn distros() -> Vec<String> {
    platform::wsl::distros().into_iter().filter(|d| !d.starts_with("docker-desktop") && check(d).is_ok()).collect()
}

/// The "host" of distribution `distro`.
pub fn host(distro: &str) -> String {
    format!("{HOST}{distro}")
}

/// The distribution of a WSL "host"; None for an SSH host or a container.
pub fn distro_of(host: &str) -> Option<&str> {
    host.strip_prefix(HOST)
}

/// WSL's own rule for names, which leaves no room for an option of `wsl.exe`.
pub(crate) fn check(distro: &str) -> Result<(), String> {
    let ok = distro.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric()) && distro.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    ok.then_some(()).ok_or_else(|| format!("invalid WSL distribution name: {distro:?}"))
}

/// `wsl.exe`'s arguments that run a shell `script` in `distro`. Whether it has a terminal
/// follows from `wsl.exe` having one.
pub(crate) fn args(distro: &str, script: &str) -> Vec<String> {
    // `wsl.exe` starts in this process's folder; scripts expect the home folder, as over ssh.
    ["-d", distro, "--exec", "sh", "-c", &format!("cd; {script}")].map(str::to_string).to_vec()
}

/// Where `distro` sees the local folder `root` by default: `C:\work\app` at `/mnt/c/work/app`,
/// and its own files, opened as `\\wsl.localhost\Ubuntu\home\me\app`, at `/home/me/app`.
/// None for a folder of another machine or distribution.
pub fn folder(distro: &str, root: &Path) -> Option<String> {
    let path = root.display().to_string().replace('\\', "/");
    let path = path.trim_end_matches('/');
    if let Some(unc) = path.strip_prefix("//") {
        let mut parts = unc.splitn(3, '/');
        let server = parts.next()?;
        if !server.eq_ignore_ascii_case("wsl.localhost") && !server.eq_ignore_ascii_case("wsl$") {
            return None;
        }
        return parts.next()?.eq_ignore_ascii_case(distro).then(|| format!("/{}", parts.next().unwrap_or("")));
    }
    let (drive, rest) = path.split_once(':')?;
    (drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic()).then(|| format!("/mnt/{}{rest}", drive.to_ascii_lowercase()))
}

/// Whether runs at `host` work on the project itself, so there is nothing to upload. A project
/// WSL cannot see (on a network drive) has a copy under `litebrisk-projects` there instead.
pub fn in_place(host: &str, root: &Path, remote_root: &str) -> bool {
    distro_of(host).is_some_and(|d| !remote_root.contains("/litebrisk-projects/") || folder(d, root).as_deref() == Some(remote_root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_as_wsl_sees_them() {
        let f = |p: &str| folder("Ubuntu", Path::new(p));
        assert_eq!(f(r"C:\work\my app").as_deref(), Some("/mnt/c/work/my app"));
        assert_eq!(f(r"D:\").as_deref(), Some("/mnt/d"));
        assert_eq!(f(r"\\wsl.localhost\Ubuntu\home\me\app").as_deref(), Some("/home/me/app"));
        assert_eq!(f(r"\\wsl$\ubuntu").as_deref(), Some("/"));
        assert_eq!(f(r"\\wsl.localhost\Debian\home\me"), None);
        assert_eq!(f(r"\\nas\share\app"), None);
        assert_eq!(f("/home/me/app"), None);
    }

    #[test]
    fn only_a_copy_is_uploaded_to() {
        let root = Path::new(r"C:\work\app");
        assert!(in_place("wsl:Ubuntu", root, "/mnt/c/work/app"));
        assert!(in_place("wsl:Ubuntu", root, "/windows/c/work/app"));
        assert!(!in_place("wsl:Ubuntu", Path::new(r"\\nas\share\app"), "/home/me/litebrisk-projects/app-1a2b3c"));
        assert!(in_place("wsl:Ubuntu", Path::new(r"\\wsl.localhost\Ubuntu\home\me\litebrisk-projects\app"), "/home/me/litebrisk-projects/app"));
        assert!(!in_place("dev-server", root, "/mnt/c/work/app"));
    }

    #[test]
    fn names_that_are_not_options() {
        assert!(check("Ubuntu-24.04").is_ok());
        assert!(check("--shutdown").is_err());
        assert!(check("a b").is_err());
        assert!(check("").is_err());
    }
}
