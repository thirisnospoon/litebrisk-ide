//! Values printed from lines of a program without a change in its files, until it ends. The hook
//! in the program (`stacks/prints.py`) does it with `sys.monitoring`, which needs Python 3.12; the
//! debugger has logpoints for it.

use crate::stacks::hook;
use crate::Command;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const VAR: &str = "LITEBRISK_IDE_PRINTS";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Print {
    pub path: PathBuf,
    /// 0-based.
    pub line: usize,
    /// `{expression}` stands for its value.
    pub message: String,
}

/// What is printed for what the user typed: `total` is `total = {total}`.
pub fn message(typed: &str) -> String {
    let typed = typed.trim();
    if typed.contains('{') { typed.to_string() } else { format!("{typed} = {{{typed}}}") }
}

/// The program `cmd` starts prints these.
pub fn attach(cmd: &mut Command, prints: &[Print]) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    hook::put_on_path(cmd)?;
    let file = hook::folder().join(format!("prints-{}-{}.json", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let list: Vec<_> = prints.iter().map(|p| json!({"path": p.path, "line": p.line + 1, "message": p.message})).collect();
    platform::fs::write_atomic(&file, &serde_json::to_vec(&list).map_err(std::io::Error::other)?)?;
    cmd.env.insert(VAR.into(), file.display().to_string());
    Ok(())
}

fn file(cmd: &Command) -> Option<&Path> {
    // The variable can be the user's own.
    cmd.env.get(VAR).map(Path::new).filter(|f| f.parent() == Some(&hook::folder()))
}

pub(crate) fn has(cmd: &Command) -> bool {
    file(cmd).is_some()
}

pub(crate) fn forget(cmd: &Command) {
    if let Some(file) = file(cmd) {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_printed_from_lines() {
        platform::dirs::use_test_config_dir();
        let dir = std::env::temp_dir().join(format!("litebrisk prints ї-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app.py");
        std::fs::write(&file, "def f(n):\n    t = 0\n    for i in range(n):\n        t += i\n    return t\n\n\nprint(f(3), flush=True)\nd = {'a': [1, 2]}\nprint('end')\n").unwrap();
        let print = |line: usize, typed: &str| Print { path: file.clone(), line, message: message(typed) };
        let mut cmd = Command { program: "python".into(), args: vec!["app.py".into()], cwd: dir.clone(), env: Default::default() };
        cmd.env.insert("PYTHONUTF8".into(), "1".into());
        attach(&mut cmd, &[print(3, "t"), print(9, "ї {d['a'][0:1]} {nope} {}"), print(9, "1 +")]).unwrap();
        let run = |cmd: &Command| platform::process::command(&cmd.program).args(&cmd.args).current_dir(&dir).envs(&cmd.env).output();
        let Ok(out) = run(&cmd) else { return platform::skip_test("python", "values_are_printed_from_lines") };
        let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert_eq!(String::from_utf8_lossy(&out.stdout).lines().collect::<Vec<_>>(), ["3", "end"]);
        if err.contains("Python 3.12 or newer is needed") {
            return platform::skip_test("python 3.12", "values_are_printed_from_lines");
        }
        let expected = "app.py:4  t = 0\napp.py:4  t = 0\napp.py:4  t = 1\napp.py:10  ї [1] <NameError: name 'nope' is not defined> {}\napp.py:10  1 + = <SyntaxError: invalid syntax>\n";
        assert_eq!(err, expected);
        forget(&cmd);
        assert!(!Path::new(&cmd.env[VAR]).exists());
        // The file went meanwhile: the program runs all the same.
        assert!(run(&cmd).unwrap().status.success());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
