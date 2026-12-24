//! Unreliable tests: which tests both passed and failed on the same code. Every finished
//! test run adds its outcomes to a small file in the project's state folder.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::SystemTime;

/// The oldest go first beyond this.
const MAX_TESTS: usize = 10_000;
/// How long a test keeps its mark after it last behaved differently.
const DAYS: u64 = 14;
const DAY: u64 = 86_400;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// What the code was: see [`fingerprint`].
    code: u64,
    passed: u32,
    failed: u32,
    /// Unix seconds of the last run.
    at: u64,
    /// The last time it had both passed and failed on the same code, with the counts then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unreliable: Option<Mark>,
}

/// "Failed 2 of 9 runs on the same code".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub at: u64,
    pub passed: u32,
    pub failed: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcomes {
    tests: HashMap<String, Entry>,
}

impl Outcomes {
    /// `results`: a test's id, how often it passed and failed in this run.
    fn add(&mut self, code: u64, results: &[(String, usize, usize)], now: u64) {
        for (id, passed, failed) in results {
            let e = self.tests.entry(id.clone()).or_default();
            if e.code != code {
                (e.code, e.passed, e.failed) = (code, 0, 0);
            }
            e.passed = e.passed.saturating_add(*passed as u32);
            e.failed = e.failed.saturating_add(*failed as u32);
            e.at = now;
            if e.passed > 0 && e.failed > 0 {
                e.unreliable = Some(Mark { at: now, passed: e.passed, failed: e.failed });
            }
        }
        if self.tests.len() > MAX_TESTS {
            let mut times: Vec<u64> = self.tests.values().map(|e| e.at).collect();
            times.sort_unstable();
            let oldest = times[times.len() - MAX_TESTS];
            self.tests.retain(|_, e| e.at >= oldest);
        }
    }

    fn marks(&self, now: u64) -> HashMap<String, Mark> {
        let recent = |m: &Mark| now.saturating_sub(m.at) <= DAYS * DAY;
        self.tests.iter().filter_map(|(id, e)| Some((id.clone(), e.unreliable.filter(recent)?))).collect()
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A number that changes with the project's code: names, sizes and times of its Python and
/// configuration files, and the interpreter. None when a file changed after `started`: then
/// nobody knows which code the tests ran.
pub(crate) fn fingerprint(root: &Path, files: &[String], python: &Path, started: SystemTime) -> Option<u64> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    python.hash(&mut h);
    for f in files.iter().filter(|f| [".py", ".toml", ".cfg", ".ini", ".txt", ".lock", ".env"].iter().any(|e| f.ends_with(e))) {
        let Ok(m) = std::fs::metadata(root.join(f)) else { continue };
        let time = m.modified().ok()?;
        if time > started {
            return None;
        }
        (f, m.len(), time).hash(&mut h);
    }
    Some(h.finish())
}

fn load(root: &Path) -> Outcomes {
    std::fs::read_to_string(project::state_file(root, "test-outcomes.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub type Marks = HashMap<String, Mark>;

/// The tests to mark, by node id.
pub fn marks(root: &Path) -> Marks {
    load(root).marks(now())
}

/// Adds a finished run and returns the tests to mark. Reads the time of every source file:
/// not for the UI thread.
pub fn record(root: &Path, python: &Path, started: SystemTime, results: &[(String, usize, usize)]) -> std::io::Result<Marks> {
    let mut all = load(root);
    let files = project::FileList::scan(root).files;
    if let Some(code) = fingerprint(root, &files, python, started).filter(|_| !results.is_empty()) {
        all.add(code, results, now());
        project::create_state_dir(root)?;
        platform::fs::write_atomic(&project::state_file(root, "test-outcomes.json"), &serde_json::to_vec(&all).map_err(std::io::Error::other)?)?;
    }
    Ok(all.marks(now()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, passed: usize, failed: usize) -> (String, usize, usize) {
        (id.to_string(), passed, failed)
    }

    #[test]
    fn only_the_same_code_counts() {
        let mut o = Outcomes::default();
        o.add(1, &[r("a", 1, 0), r("b", 1, 0), r("c", 7, 3)], 100);
        o.add(1, &[r("a", 0, 1)], 200);
        o.add(2, &[r("b", 0, 1)], 200);
        let m = o.marks(300);
        assert_eq!(m.len(), 2);
        assert_eq!(m["a"], Mark { at: 200, passed: 1, failed: 1 });
        assert_eq!(m["c"], Mark { at: 100, passed: 7, failed: 3 });
        // A change of the code does not clear the mark; time does.
        o.add(3, &[r("a", 1, 0)], 400);
        assert!(o.marks(500).contains_key("a"));
        assert!(o.marks(400 + (DAYS + 1) * DAY).is_empty());
    }

    #[test]
    fn the_file_stays_small() {
        let mut o = Outcomes::default();
        for k in 0..12 {
            o.add(1, &(0..1000).map(|i| r(&format!("t{k}-{i}"), 1, 0)).collect::<Vec<_>>(), k);
        }
        assert_eq!(o.tests.len(), MAX_TESTS);
        assert!(!o.tests.contains_key("t0-1") && o.tests.contains_key("t11-1"));
    }

    #[test]
    fn code_that_changed_during_the_run_says_nothing() {
        let dir = std::env::temp_dir().join(format!("litebrisk-flaky-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.py"), "x").unwrap();
        let files = ["a.py".to_string(), "gone.py".to_string()];
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        let a = fingerprint(&dir, &files, Path::new("py"), later).unwrap();
        assert_eq!(fingerprint(&dir, &files, Path::new("py"), later), Some(a));
        assert_ne!(fingerprint(&dir, &files, Path::new("py2"), later), Some(a));
        assert_eq!(fingerprint(&dir, &files, Path::new("py"), SystemTime::UNIX_EPOCH), None);
        std::fs::write(dir.join("a.py"), "xy").unwrap();
        assert_ne!(fingerprint(&dir, &files, Path::new("py"), later), Some(a));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
