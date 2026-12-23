//! Which tests ran the changed lines, from the contexts the last run with coverage recorded.

use crate::exec;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const SCRIPT: &str = include_str!("contexts.py");
const LINES: &str = include_str!("contexts_lines.py");
const LIMIT: Duration = Duration::from_secs(20);

/// The node ids, without parameters, of the tests that ran one of `lines` (0-based, by project
/// path) in the run that wrote `data`. None of them without such a run or when it kept no
/// contexts: the choice of tests then rests on the code alone.
pub fn tests_of(python: &Path, root: &Path, data: &Path, lines: &HashMap<String, HashSet<usize>>, cancel: &AtomicBool) -> HashSet<String> {
    let files: HashMap<String, Vec<usize>> =
        lines.iter().filter(|(_, l)| !l.is_empty()).map(|(rel, l)| (root.join(rel).to_string_lossy().into_owned(), l.iter().map(|n| n + 1).collect())).collect();
    if files.is_empty() || !data.is_file() {
        return HashSet::new();
    }
    let job = serde_json::json!({ "data": data.to_string_lossy(), "files": files }).to_string();
    let mut c = platform::process::command(python);
    // Isolated: a `json.py` of the project must not come in place of the library's.
    c.args(["-I", "-X", "utf8", "-c", SCRIPT]);
    let Ok(out) = exec::run(c, Some(job), LIMIT, cancel) else { return HashSet::new() };
    let names: Vec<String> = serde_json::from_str(&out.stdout).unwrap_or_default();
    names.iter().map(|n| plain(n)).collect()
}

/// The lines (0-based, by project path) that `test` ran in the run that wrote `data`; empty
/// when it kept no contexts.
pub fn lines_of(python: &Path, root: &Path, data: &Path, test: &str, cancel: &AtomicBool) -> HashMap<String, HashSet<usize>> {
    if !data.is_file() {
        return HashMap::new();
    }
    let job = serde_json::json!({ "data": data.to_string_lossy(), "test": test }).to_string();
    let mut c = platform::process::command(python);
    c.args(["-I", "-X", "utf8", "-c", LINES]);
    let Ok(out) = exec::run(c, Some(job), LIMIT, cancel) else { return HashMap::new() };
    let found: HashMap<String, Vec<usize>> = serde_json::from_str(&out.stdout).unwrap_or_default();
    let key = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let root = format!("{}/", key(root).trim_end_matches('/'));
    // Python writes the drive as it likes.
    let inside = |p: &str| p.get(..root.len()).filter(|s| if cfg!(windows) { s.to_lowercase() == root.to_lowercase() } else { *s == root }).map(|_| p[root.len()..].to_string());
    found.into_iter().filter_map(|(p, lines)| Some((inside(&key(Path::new(&p)))?, lines.into_iter().filter_map(|n| n.checked_sub(1)).collect()))).collect()
}

/// `tests/test_a.py::test_x[1-2]` without its parameters; a parameter may have `::` in it.
fn plain(id: &str) -> String {
    let name = id.find("::").unwrap_or(id.len());
    id[name..].find('[').map_or(id, |i| &id[..name + i]).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_ids_without_parameters() {
        for (id, want) in [
            ("tests/test_a.py::test_x", "tests/test_a.py::test_x"),
            ("tests/test_a.py::T::test_x[a::b[0]]", "tests/test_a.py::T::test_x"),
            ("te[1]/test_a.py::test_x[run 2]", "te[1]/test_a.py::test_x"),
            ("odd", "odd"),
        ] {
            assert_eq!(plain(id), want);
        }
    }

    #[test]
    fn no_data_no_tests() {
        let lines = HashMap::from([("a.py".to_string(), HashSet::from([1]))]);
        let none = tests_of(Path::new("no-python"), Path::new("."), Path::new("no-such-file"), &lines, &AtomicBool::new(false));
        assert!(none.is_empty());
    }
}
