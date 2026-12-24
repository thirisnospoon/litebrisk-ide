//! The hook on the path of the Python programs Litebrisk IDE runs: a `sitecustomize` that passes
//! on to the user's own, and parts that it reads when the environment asks for them.

use crate::Command;
use std::path::PathBuf;

const FILES: [(&str, &str); 5] = [
    ("sitecustomize.py", include_str!("hook.py")),
    ("crash.py", include_str!("crash.py")),
    ("prints.py", include_str!("prints.py")),
    ("memory.py", crate::memory::MODULE),
    ("as_code.py", crate::as_code::MODULE),
];

pub(crate) fn folder() -> PathBuf {
    // Not the shared temporary folder: what is in here runs in the user's programs. Nor the
    // cache folder: a Python from the Microsoft Store sees another %LOCALAPPDATA%.
    platform::dirs::config_dir().join("stacks")
}

/// Puts the hook on the path of the program `cmd` starts, once.
pub(crate) fn put_on_path(cmd: &mut Command) -> std::io::Result<()> {
    let hook = folder().join("hook");
    for (name, text) in FILES {
        let file = hook.join(name);
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text) {
            std::fs::create_dir_all(&hook)?;
            platform::fs::write_atomic(&file, text.as_bytes())?;
        }
    }
    // First, or a sitecustomize of the user's would hide it; it passes on to that one.
    let separator = platform::shell::path_separator();
    let own = cmd.env.get("PYTHONPATH").cloned().or_else(|| std::env::var("PYTHONPATH").ok()).filter(|p| !p.is_empty());
    let hook = hook.display().to_string();
    let path = match own {
        Some(p) if p == hook || p.starts_with(&format!("{hook}{separator}")) => p,
        Some(p) => format!("{hook}{separator}{p}"),
        None => hook,
    };
    cmd.env.insert("PYTHONPATH".into(), path);
    Ok(())
}
