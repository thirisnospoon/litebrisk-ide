//! The Commit window's Before Commit options (the commit options gear), kept per
//! project in its state folder ([`crate::state_file`]): `commit.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommitChecks {
    pub reformat: bool,
    pub optimize_imports: bool,
    /// ruff check on the files being committed.
    pub analyze: bool,
    pub run_tests: bool,
    /// The run configuration Run Tests starts; kept while Run Tests is off.
    pub test_config: Option<String>,
    /// Run Tests runs the tests the committed changes can affect, not the configuration.
    pub changed_tests: bool,
    /// Look for keys, private files, conflict markers and big files in what is added.
    pub guard: bool,
    /// The biggest file `guard` lets through, in megabytes.
    pub max_file_mb: u32,
    /// The repository's own Git hooks; off: `git commit --no-verify`.
    pub run_hooks: bool,
    /// Do not point out debugging code (`print()`, `breakpoint()`) in the added lines.
    pub ignore_debug_code: bool,
}

impl Default for CommitChecks {
    fn default() -> Self {
        Self {
            reformat: false,
            optimize_imports: false,
            analyze: false,
            run_tests: false,
            test_config: None,
            changed_tests: false,
            guard: true,
            max_file_mb: 5,
            run_hooks: true,
            ignore_debug_code: false,
        }
    }
}

impl CommitChecks {
    pub fn file(root: &Path) -> PathBuf {
        crate::state_file(root, "commit.json")
    }

    /// The saved options, or the default ones. A file that does not parse is kept as `.bak`.
    pub fn load(root: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(Self::file(root)) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = std::fs::copy(Self::file(root), Self::file(root).with_extension("json.bak"));
            Self::default()
        })
    }

    /// Write the options (through a temporary file, so a crash never leaves half of one).
    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        crate::create_state_dir(root)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)? + "\n";
        let tmp = Self::file(root).with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, Self::file(root))
    }

    /// Whether a commit has anything to do before it runs.
    pub fn any(&self) -> bool {
        self.guard || self.reformat || self.optimize_imports || self.analyze || self.for_changes() || self.tests().is_some()
    }

    /// The configuration to run before committing, when Run Tests is on and one is chosen.
    pub fn tests(&self) -> Option<&str> {
        self.test_config.as_deref().filter(|_| self.run_tests && !self.changed_tests)
    }

    /// Whether to run the tests for the committed changes.
    pub fn for_changes(&self) -> bool {
        self.run_tests && self.changed_tests
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_broken_file() {
        platform::dirs::use_test_config_dir();
        let d = std::env::temp_dir().join(format!("litebrisk-commit-checks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(CommitChecks::load(&d), CommitChecks::default());
        let off = CommitChecks { guard: false, ..Default::default() };
        assert!(CommitChecks::default().any() && !off.any());
        let c = CommitChecks { analyze: true, test_config: Some("tests".into()), ..Default::default() };
        assert_eq!(c.tests(), None, "a chosen configuration does not run while Run Tests is off");
        c.save(&d).unwrap();
        assert_eq!(CommitChecks::load(&d), c);
        let c = CommitChecks { run_tests: true, ..c };
        assert_eq!(c.tests(), Some("tests"));
        let c = CommitChecks { changed_tests: true, ..c };
        assert_eq!((c.tests(), c.for_changes()), (None, true));
        assert!(CommitChecks { analyze: false, guard: false, ..c }.any());
        // Unknown keys are ignored, missing ones are as by default.
        std::fs::write(CommitChecks::file(&d), r#"{"reformat": true, "later": 1}"#).unwrap();
        assert_eq!(CommitChecks::load(&d), CommitChecks { reformat: true, ..Default::default() });
        std::fs::write(CommitChecks::file(&d), "{broken").unwrap();
        assert_eq!(CommitChecks::load(&d), CommitChecks::default());
        assert!(CommitChecks::file(&d).with_extension("json.bak").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
