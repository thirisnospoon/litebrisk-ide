//! Which system this is, for people to read (an error report).

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// `Windows 11 (build 26100), x86_64`, `Ubuntu 24.04.1 LTS, x86_64`, `macOS 15.1, aarch64`.
/// Reads a small file or the registry.
pub fn description() -> String {
    format!("{}, {}", sys::name(), std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_the_system() {
        let d = super::description();
        assert!(d.ends_with(std::env::consts::ARCH) && !d.starts_with(','), "{d}");
        if cfg!(windows) {
            assert!(d.starts_with("Windows 1") && d.contains("(build "), "{d}");
        }
    }
}
