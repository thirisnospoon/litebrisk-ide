//! Shells: the ones the Terminal offers, and how a command line is run through one.

/// A shell the Terminal can start.
#[derive(Clone, Debug)]
pub struct Shell {
    pub label: &'static str,
    pub program: String,
    pub args: Vec<String>,
}

/// The shells on this machine, the default first. On Windows that is Windows PowerShell,
/// then PowerShell 7, Command Prompt and Git Bash where installed. WSL is not offered:
/// starting it boots its virtual machine. Elsewhere it is the login shell (`$SHELL`), then
/// bash, zsh and fish where installed.
pub fn shells() -> Vec<Shell> {
    if !cfg!(windows) {
        let login = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        let login_name = login.rsplit('/').next().unwrap_or(&login).to_string();
        let mut v = vec![Shell { label: "Shell", program: login, args: Vec::new() }];
        for sh in ["bash", "zsh", "fish"] {
            if login_name == sh {
                continue;
            }
            if let Some(p) = ["/usr/bin", "/bin", "/usr/local/bin"].iter().map(|d| format!("{d}/{sh}")).find(|p| std::path::Path::new(p).is_file()) {
                v.push(Shell { label: sh, program: p, args: Vec::new() });
            }
        }
        return v;
    }
    let mut v = vec![Shell { label: "PowerShell", program: powershell(), args: vec!["-NoLogo".into()] }];
    let pf =
        |sub: &str| ["ProgramFiles", "ProgramW6432"].iter().filter_map(std::env::var_os).map(|d| std::path::PathBuf::from(d).join(sub)).find(|p| p.is_file());
    if let Some(p) = pf(r"PowerShell\7\pwsh.exe") {
        v.push(Shell { label: "PowerShell 7", program: p.display().to_string(), args: vec!["-NoLogo".into()] });
    }
    v.push(Shell { label: "Command Prompt", program: system32("cmd.exe"), args: Vec::new() });
    if let Some(p) = pf(r"Git\bin\bash.exe") {
        v.push(Shell { label: "Git Bash", program: p.display().to_string(), args: vec!["--login".into(), "-i".into()] });
    }
    v
}

/// Windows PowerShell by its full path. ConPTY starts a shell through CreateProcess, which
/// looks in the current folder before PATH, and that folder can be an untrusted project's.
pub fn powershell() -> String {
    system32(r"WindowsPowerShell\v1.0\powershell.exe")
}

/// A program of Windows by its full path under `%SystemRoot%\System32` (for the same reason
/// as [`powershell`]); its bare file name when it is not there.
pub fn system32(rel: &str) -> String {
    let system = std::env::var_os("SystemRoot").map(|r| std::path::Path::new(&r).join("System32").join(rel));
    let bare = || rel.rsplit('\\').next().unwrap_or(rel).to_string();
    system.filter(|p| p.is_file()).map(|p| p.display().to_string()).unwrap_or_else(bare)
}

/// The shell a new terminal starts: Windows PowerShell; `None` elsewhere, where the terminal
/// takes `$SHELL` or the passwd entry itself.
pub fn default_shell() -> Option<(String, Vec<String>)> {
    if cfg!(windows) {
        Some((powershell(), vec!["-NoLogo".into()]))
    } else {
        None
    }
}

/// The program and arguments that run `line` through the system shell: `%ComSpec% /C line`
/// (System32's `cmd.exe` when unset) on Windows, `/bin/sh -c line` elsewhere.
pub fn command_line(line: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        (std::env::var("ComSpec").ok().filter(|c| !c.is_empty()).unwrap_or_else(|| system32("cmd.exe")), vec!["/C".into(), line.into()])
    } else {
        ("/bin/sh".into(), vec!["-c".into(), line.into()])
    }
}

/// The separator of the folders in `PATH`: `;` on Windows, `:` elsewhere.
pub fn path_separator() -> &'static str {
    if cfg!(windows) {
        ";"
    } else {
        ":"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn command_line_ends_with_the_line() {
        let (program, args) = super::command_line("echo hi");
        assert!(!program.is_empty());
        assert_eq!(args.last().map(String::as_str), Some("echo hi"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_shells_by_full_path() {
        for s in super::shells() {
            assert!(std::path::Path::new(&s.program).is_absolute(), "{}: {}", s.label, s.program);
        }
        assert!(super::system32("cmd.exe").to_lowercase().ends_with(r"\system32\cmd.exe"));
    }

    #[test]
    fn the_default_shell_comes_first() {
        let shells = super::shells();
        if let Some((program, _)) = super::default_shell() {
            assert_eq!(shells[0].program, program);
        }
    }
}
