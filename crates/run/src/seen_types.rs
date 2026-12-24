//! A run that writes down the types that come into the project's functions and out of them
//! (`seen_types.py`); `quality::seen` makes annotations of what it wrote.

use crate::{split_args, Command, RunConfig};
use std::path::{Path, PathBuf};

const SCRIPT: &str = include_str!("seen_types.py");

/// Where a run writes what it saw. Outside the project, like the results of tests.
pub fn out_file(root: &Path) -> PathBuf {
    project::state_file(root, "seen-types-run.json")
}

/// `python [opts] litebrisk_types.py OUT ROOT <the rest>` (scripts, `-m module` and pytest).
pub fn wrap(cmd: &mut Command, cfg: &RunConfig, root: &Path) -> std::io::Result<()> {
    let script = crate::pytest::plugin_dir()?.join("litebrisk_types.py");
    if std::fs::read_to_string(&script).ok().as_deref() != Some(SCRIPT) {
        platform::fs::write_atomic(&script, SCRIPT.as_bytes())?;
    }
    let out = out_file(root);
    project::create_state_dir(root)?;
    // What an earlier run left must not be taken for this one's.
    match std::fs::remove_file(&out) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let at = split_args(&cfg.interpreter_options).len().min(cmd.args.len());
    cmd.args.splice(at..at, [script.display().to_string(), out.display().to_string(), root.display().to_string()]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_gets_the_program_after_the_script() {
        let root = std::env::temp_dir().join(format!("litebrisk-типи run {}", std::process::id()));
        let mut cmd = Command { program: "python".into(), args: ["-X", "dev", "-m", "pytest", "tests"].map(String::from).to_vec(), cwd: root.clone(), env: Default::default() };
        let cfg = RunConfig { interpreter_options: "-X dev".into(), ..Default::default() };
        wrap(&mut cmd, &cfg, &root).unwrap();
        assert_eq!(cmd.args[..2], ["-X", "dev"]);
        assert!(cmd.args[2].ends_with("litebrisk_types.py") && cmd.args[3].ends_with("seen-types-run.json"));
        assert_eq!(cmd.args[4], root.display().to_string());
        assert_eq!(cmd.args[5..], ["-m", "pytest", "tests"]);
    }
}
