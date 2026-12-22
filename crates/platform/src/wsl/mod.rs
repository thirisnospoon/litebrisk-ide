//! Windows Subsystem for Linux: which distributions are installed and whether one runs.
//! Neither question starts WSL's virtual machine, which takes memory and some seconds.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// The installed distributions by name, the default one first. Empty without WSL.
pub fn distros() -> Vec<String> {
    sys::distros()
}

/// Whether `distro` is running now.
pub fn running(distro: &str) -> bool {
    let mut c = std::process::Command::new(program());
    c.args(["--list", "--running", "--quiet"]).env("WSL_UTF8", "1").stdin(std::process::Stdio::null());
    crate::process::no_window(&mut c);
    c.output().is_ok_and(|o| o.status.success() && lists(&o.stdout, distro))
}

/// `wsl.exe`, by its full path.
pub fn program() -> std::path::PathBuf {
    crate::shell::system32("wsl.exe").into()
}

/// Whether `wsl --list --quiet` printed `distro`. A `wsl.exe` that does not know `WSL_UTF8`
/// prints UTF-16.
fn lists(out: &[u8], distro: &str) -> bool {
    let text: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    String::from_utf8_lossy(&text).lines().any(|l| l.trim() == distro)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_a_distro_in_either_encoding() {
        let utf16: Vec<u8> = "Ubuntu\r\nDebian\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(super::lists(b"Ubuntu\r\nDebian\r\n", "Debian"));
        assert!(super::lists(&utf16, "Debian"));
        assert!(!super::lists(b"Ubuntu-24.04\r\n", "Ubuntu"));
    }
}
