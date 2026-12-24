//! Command-line options that do their job and exit without opening a window:
//! `--version`, `--help`, and on Linux `--install` / `--uninstall` (Windows has the setup).
//! Anything else is a file or folder to open.

const HELP: &str = "usage: litebrisk-ide [FILE | FOLDER [FILE]]

Opens FOLDER as a project (and FILE in it), or FILE alone: in the window whose project holds
it, else in a light window with an editor only. Without an argument the last project opens
again.

options:
  --install     install this copy for the current user (Linux): the program goes to
                ~/.local/share/litebrisk-ide, with a menu entry and the litebrisk-ide command
                in ~/.local/bin
  --uninstall   remove that install (settings in ~/.config/litebrisk-ide stay)
  --version     print the version
  --help        print this help";

/// The exit code when `arg` was an option, `None` when the IDE should start.
pub fn run(arg: Option<&str>) -> Option<i32> {
    let version = env!("CARGO_PKG_VERSION");
    match arg? {
        "--version" | "-V" => {
            println!("Litebrisk IDE {version}");
            Some(0)
        }
        "--help" | "-h" => {
            println!("{HELP}");
            Some(0)
        }
        "--install" => Some(report(install(version))),
        "--uninstall" => Some(report(platform::install::uninstall().map(|()| "Litebrisk IDE is uninstalled. Its settings stay.".to_string()))),
        a if a.starts_with("--") => {
            eprintln!("litebrisk-ide: unknown option {a}\n\n{HELP}");
            Some(2)
        }
        _ => None,
    }
}

fn install(version: &str) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let from = exe.parent().ok_or("the program has no folder")?;
    let dir = platform::install::install_from(from, version)?;
    let on_path =
        std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| platform::dirs::home().is_some_and(|h| d == h.join(".local/bin"))));
    let mut msg = format!("Litebrisk IDE {version} is installed in {}. It is in the applications menu", dir.display());
    msg.push_str(if on_path { " and starts with `litebrisk-ide`." } else { "; add ~/.local/bin to PATH to start it with `litebrisk-ide`." });
    Ok(msg)
}

fn report(r: Result<String, String>) -> i32 {
    match r {
        Ok(m) => {
            println!("{m}");
            0
        }
        Err(e) => {
            eprintln!("litebrisk-ide: {e}");
            1
        }
    }
}
