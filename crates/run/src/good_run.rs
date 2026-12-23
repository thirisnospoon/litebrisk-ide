//! What a test last passed with and what it fails with: the project's files, the packages, the
//! environment variables and Python. Every finished test run is kept in a small file of the
//! project's state folder, as fingerprints: no text of a file and no value of a variable.

use crate::env::installed;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::time::SystemTime;

const FILE: &str = "test-runs.json";
/// Runs that differ in something; a test whose run is older than these is forgotten.
const MAX_RUNS: usize = 24;
const MAX_FILES: usize = 5000;
const MAX_SIZE: u64 = 1 << 20;
/// Files a test can depend on. `.env` files are seen through the variables they set.
const ENDS: &[&str] = &[".py", ".pyi", ".toml", ".cfg", ".ini", ".txt", ".lock", ".json", ".yaml", ".yml", ".sql", ".html", ".jinja", ".jinja2", ".csv", ".xml"];

/// What a run was made with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Made {
    python: String,
    packages: BTreeMap<String, String>,
    /// Sixteen bits of a salted hash: enough to see a change, too few to find the value out.
    env: BTreeMap<String, u16>,
    files: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Run {
    id: u64,
    /// Unix milliseconds of its last run.
    at: u64,
    /// The last commit at that time.
    commit: Option<String>,
    made: Made,
}

/// The runs in which a test last passed and last failed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Ends {
    good: Option<u64>,
    bad: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Runs {
    salt: u64,
    runs: Vec<Run>,
    tests: HashMap<String, Ends>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub rel: String,
    /// The fingerprint of its text then and now ([`text_mark`]); `None`: it was not there.
    pub was: Option<u64>,
    pub now: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Added,
    Removed,
    Changed,
}

/// What differs between the last run in which a test passed and the one in which it failed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Difference {
    /// Unix milliseconds.
    pub passed_at: u64,
    pub failed_at: u64,
    pub commit: Option<String>,
    pub files: Vec<FileChange>,
    /// Name, the version then, the version now.
    pub packages: Vec<(String, Option<String>, Option<String>)>,
    pub env: Vec<(String, How)>,
    pub python: Option<(String, String)>,
}

impl Difference {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.packages.is_empty() && self.env.is_empty() && self.python.is_none()
    }
}

/// FNV-1a: the same in every version of the program.
fn hash(salt: u64, bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325 ^ salt, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// The fingerprint of a file's text, whatever its line ends are.
pub fn text_mark(text: &str) -> u64 {
    hash(0, text.trim_start_matches('\u{feff}').bytes().filter(|b| *b != b'\r'))
}

/// Variables that differ from run to run by themselves, or are set by the IDE.
fn is_noise(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.starts_with("LITEBRISK_") || name.starts_with('=') || matches!(name.as_str(), "PYTHONPATH" | "PYTEST_CURRENT_TEST" | "PYTEST_ADDOPTS" | "COLUMNS" | "LINES" | "TERM" | "PWD" | "OLDPWD" | "SHLVL" | "_")
}

impl Made {
    /// Reads every source file: not for the UI thread. `env`: the variables of the run on top
    /// of those of this process.
    fn read(root: &Path, files: &[String], python: (&Path, &str), env: &HashMap<String, String>, salt: u64) -> Self {
        let mark = |f: &String| {
            let p = root.join(f);
            let small = std::fs::metadata(&p).is_ok_and(|m| m.len() <= MAX_SIZE);
            Some((f.clone(), text_mark(&String::from_utf8_lossy(&std::fs::read(p).ok().filter(|_| small)?))))
        };
        let wanted = |f: &&String| ENDS.iter().any(|e| f.to_ascii_lowercase().ends_with(e));
        let mut vars: HashMap<String, String> = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.to_string_lossy().into_owned()))).collect();
        vars.extend(env.iter().map(|(k, v)| (k.clone(), v.clone())));
        let value = |(k, v): (String, String)| {
            let h = hash(salt, k.bytes().chain([0]).chain(v.bytes()));
            (k, (h ^ h >> 16 ^ h >> 32 ^ h >> 48) as u16)
        };
        Made {
            python: python.1.to_string(),
            packages: installed::dists(python.0).unwrap_or_default().into_iter().map(|(n, d)| (n, d.version)).collect(),
            env: vars.into_iter().filter(|(k, _)| !is_noise(k)).map(value).collect(),
            files: files.iter().filter(wanted).take(MAX_FILES).filter_map(mark).collect(),
        }
    }
}

/// The keys of both maps whose values differ.
fn differ<V: PartialEq + Clone>(was: &BTreeMap<String, V>, now: &BTreeMap<String, V>) -> Vec<(String, Option<V>, Option<V>)> {
    let keys: std::collections::BTreeSet<&String> = was.keys().chain(now.keys()).collect();
    keys.into_iter().map(|k| (k.clone(), was.get(k).cloned(), now.get(k).cloned())).filter(|(_, a, b)| a != b).collect()
}

fn difference(good: &Run, bad: &Run) -> Difference {
    let (g, b) = (&good.made, &bad.made);
    let how = |a: Option<u16>, b: Option<u16>| match (a, b) {
        (None, _) => How::Added,
        (_, None) => How::Removed,
        _ => How::Changed,
    };
    Difference {
        passed_at: good.at,
        failed_at: bad.at,
        commit: good.commit.clone(),
        files: differ(&g.files, &b.files).into_iter().map(|(rel, was, now)| FileChange { rel, was, now }).collect(),
        packages: differ(&g.packages, &b.packages),
        env: differ(&g.env, &b.env).into_iter().map(|(k, x, y)| (k, how(x, y))).collect(),
        python: (g.python != b.python).then(|| (g.python.clone(), b.python.clone())),
    }
}

impl Runs {
    fn add(&mut self, made: Made, commit: Option<String>, results: &[(String, usize, usize)], now: u64) {
        let id = match self.runs.iter_mut().find(|r| r.made == made) {
            Some(r) => {
                (r.at, r.commit) = (now, commit);
                r.id
            }
            None => {
                let id = self.runs.iter().map(|r| r.id + 1).max().unwrap_or(0);
                self.runs.push(Run { id, at: now, commit, made });
                id
            }
        };
        for (test, passed, failed) in results {
            let ends = self.tests.entry(test.clone()).or_default();
            if *failed > 0 {
                ends.bad = Some(id);
            } else if *passed > 0 {
                *ends = Ends { good: Some(id), bad: None };
            }
        }
        let used: HashSet<u64> = self.tests.values().flat_map(|e| [e.good, e.bad]).flatten().collect();
        self.runs.retain(|r| r.id == id || used.contains(&r.id));
        self.runs.sort_by_key(|r| std::cmp::Reverse(r.at));
        self.runs.truncate(MAX_RUNS);
        let kept: HashSet<u64> = self.runs.iter().map(|r| r.id).collect();
        self.tests.retain(|_, e| {
            e.good = e.good.filter(|g| kept.contains(g));
            e.bad = e.bad.filter(|b| kept.contains(b));
            e.good.is_some() || e.bad.is_some()
        });
    }

    fn compare(&self, test: &str) -> Option<Difference> {
        let e = self.tests.get(test)?;
        let run = |id: Option<u64>| self.runs.iter().find(|r| Some(r.id) == id);
        Some(difference(run(e.good)?, run(e.bad)?))
    }
}

fn load(root: &Path) -> Runs {
    let read = std::fs::read(project::state_file(root, FILE)).ok().and_then(|t| serde_json::from_slice(&t).ok());
    read.unwrap_or_else(|| Runs { salt: std::hash::RandomState::new().build_hasher().finish(), ..Default::default() })
}

/// Adds a finished run; `results`: a test's id, how often it passed and failed. Nothing is
/// kept when a source changed after `started`: nobody knows which text the tests ran.
pub fn record(root: &Path, python: (&Path, &str), env: &HashMap<String, String>, commit: Option<String>, started: SystemTime, results: &[(String, usize, usize)]) -> std::io::Result<()> {
    let files = project::FileList::scan(root).files;
    if results.is_empty() || crate::flaky::fingerprint(root, &files, python.0, started).is_none() {
        return Ok(());
    }
    let mut runs = load(root);
    let made = Made::read(root, &files, python, env, runs.salt);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    runs.add(made, commit, results, now);
    project::create_state_dir(root)?;
    platform::fs::write_atomic(&project::state_file(root, FILE), &serde_json::to_vec(&runs).map_err(std::io::Error::other)?)
}

/// What differs between the last good run of `test` and its last failed one; `None` when it
/// never passed here, or has not failed since.
pub fn compare(root: &Path, test: &str) -> Option<Difference> {
    load(root).compare(test)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(files: &[(&str, u64)], packages: &[(&str, &str)], env: &[(&str, u16)], python: &str) -> Made {
        let text = |s: &&str| s.to_string();
        Made {
            python: python.into(),
            packages: packages.iter().map(|(a, b)| (text(a), text(b))).collect(),
            env: env.iter().map(|(a, b)| (text(a), *b)).collect(),
            files: files.iter().map(|(a, b)| (text(a), *b)).collect(),
        }
    }

    fn r(id: &str, passed: usize, failed: usize) -> (String, usize, usize) {
        (id.to_string(), passed, failed)
    }

    #[test]
    fn what_changed_since_it_passed() {
        let mut runs = Runs::default();
        runs.add(made(&[("a.py", 1), ("gone.py", 2)], &[("rich", "1")], &[("KEY", 1), ("OLD", 1)], "3.12.1"), Some("abc".into()), &[r("t", 1, 0), r("other", 0, 1)], 10);
        assert_eq!(runs.compare("t"), None);
        let now = made(&[("a.py", 9), ("нов.py", 3)], &[("rich", "2"), ("attrs", "5")], &[("KEY", 2), ("NEW", 1)], "3.13.0");
        runs.add(now.clone(), None, &[r("t", 0, 1), r("other", 0, 1)], 20);
        let d = runs.compare("t").unwrap();
        assert_eq!((d.passed_at, d.failed_at, d.commit.as_deref()), (10, 20, Some("abc")));
        let f = |rel: &str, was, now| FileChange { rel: rel.into(), was, now };
        assert_eq!(d.files, [f("a.py", Some(1), Some(9)), f("gone.py", Some(2), None), f("нов.py", None, Some(3))]);
        assert_eq!(d.packages, [("attrs".into(), None, Some("5".into())), ("rich".into(), Some("1".into()), Some("2".into()))]);
        assert_eq!(d.env, [("KEY".into(), How::Changed), ("NEW".into(), How::Added), ("OLD".into(), How::Removed)]);
        assert_eq!(d.python, Some(("3.12.1".into(), "3.13.0".into())));
        assert_eq!(runs.compare("other"), None, "it never passed");
        // It failed again with the same things: the last good run stays.
        runs.add(now.clone(), None, &[r("t", 0, 1)], 30);
        assert_eq!(runs.compare("t").unwrap().passed_at, 10);
        // Passed and failed with the same things.
        runs.add(now.clone(), None, &[r("t", 1, 0)], 40);
        assert_eq!(runs.compare("t"), None);
        runs.add(now, None, &[r("t", 0, 1)], 50);
        assert!(runs.compare("t").unwrap().is_empty());
    }

    #[test]
    fn old_runs_are_forgotten() {
        let mut runs = Runs::default();
        for i in 0..100u64 {
            runs.add(made(&[("a.py", i)], &[], &[], ""), None, &[r(&format!("t{i}"), 1, 0), r("same", 1, 0)], i);
        }
        assert_eq!((runs.runs.len(), runs.tests.len()), (MAX_RUNS, MAX_RUNS + 1));
        assert!(runs.tests.contains_key("t99") && !runs.tests.contains_key("t0"));
    }

    #[test]
    fn a_run_on_the_disk() {
        platform::dirs::use_test_config_dir();
        let root = std::env::temp_dir().join(format!("litebrisk good ї-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.py"), "x = 1\r\n").unwrap();
        std::fs::write(root.join(".env"), "PASSWORD=pa55word\n").unwrap();
        let python = (Path::new("no-python"), "3.12.0");
        let later = SystemTime::now() + std::time::Duration::from_secs(3600);
        let env = |v: &str| HashMap::from([("PASSWORD".to_string(), v.to_string()), ("LITEBRISK_IDE_X".to_string(), v.to_string())]);
        record(&root, python, &env("pa55word"), None, later, &[r("t", 1, 0)]).unwrap();
        std::fs::write(root.join("a.py"), "x = 2\r\n").unwrap();
        // The files are newer than the start of the run: not kept.
        record(&root, python, &env("other"), None, SystemTime::UNIX_EPOCH, &[r("t", 0, 1)]).unwrap();
        assert_eq!(compare(&root, "t"), None);
        record(&root, python, &env("other"), None, later, &[r("t", 0, 1)]).unwrap();
        let d = compare(&root, "t").unwrap();
        assert_eq!(d.files, [FileChange { rel: "a.py".into(), was: Some(text_mark("x = 1\n")), now: Some(text_mark("x = 2\n")) }]);
        assert_eq!(d.env, [("PASSWORD".to_string(), How::Changed)]);
        let kept = std::fs::read_to_string(project::state_file(&root, FILE)).unwrap();
        assert!(!kept.contains("pa55word") && !kept.contains("x = 1"));
        std::fs::write(project::state_file(&root, FILE), "{ broken").unwrap();
        assert_eq!(compare(&root, "t"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
