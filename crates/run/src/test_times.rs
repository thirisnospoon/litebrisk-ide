//! Why the tests are slow: the slowest tests with their setup and teardown apart, what every
//! fixture took over the whole run, and the import of the test modules. The numbers come from
//! the pytest plugin (`litebrisk_pytest.py`).

use crate::pytest::TestTree;
use serde::Deserialize;
use std::path::PathBuf;

/// All runs of one fixture.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Fixture {
    pub name: String,
    /// `function`, `class`, `module`, `package` or `session`.
    pub scope: String,
    pub file: String,
    /// 1-based.
    pub line: Option<usize>,
    /// It comes with pytest or a plugin.
    pub library: bool,
    /// The fixtures it asks for.
    pub uses: Vec<String>,
    pub count: usize,
    /// Seconds of all its setups, without those of the fixtures it asks for.
    pub setup: f64,
    pub teardown: f64,
    /// The slowest setup.
    pub slowest: f64,
    /// Test modules it was made for.
    pub modules: usize,
    /// Different parameters it was made with.
    pub params: usize,
}

impl Fixture {
    pub fn total(&self) -> f64 {
        self.setup + self.teardown
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleTime {
    pub id: String,
    pub file: PathBuf,
    /// Its import and the search for tests in it.
    pub seconds: f64,
}

/// Every worker of pytest-xdist imports the modules: the slowest counts.
pub(crate) fn add_module(all: &mut Vec<ModuleTime>, id: String, file: String, seconds: f64) {
    match all.iter_mut().find(|m| m.id == id) {
        Some(m) => m.seconds = m.seconds.max(seconds),
        None => all.push(ModuleTime { id, file: PathBuf::from(file), seconds }),
    }
}

/// The fixtures of one process, added to those of the others.
pub(crate) fn add_fixtures(all: &mut Vec<Fixture>, new: Vec<Fixture>) {
    for f in new {
        match all.iter_mut().find(|a| a.name == f.name && a.file == f.file && a.line == f.line && a.scope == f.scope) {
            Some(a) => {
                a.count += f.count;
                a.setup += f.setup;
                a.teardown += f.teardown;
                a.slowest = a.slowest.max(f.slowest);
                a.modules += f.modules;
                a.params = a.params.max(f.params);
            }
            None => all.push(f),
        }
    }
}

/// What a wider scope of a fixture would change.
#[derive(Clone, Debug, PartialEq)]
pub struct Wider {
    pub scope: &'static str,
    pub times: usize,
    /// Seconds, at most: when every setup takes as long as now.
    pub saves: f64,
    /// A fixture it asks for that is made more often: pytest refuses the wider scope with it.
    pub blocked: Option<String>,
}

fn width(scope: &str) -> usize {
    ["function", "class", "module", "package", "session"].iter().position(|s| *s == scope).unwrap_or(0)
}

/// Less than this is no reason to change a fixture.
const WORTH: f64 = 0.1;

/// Whether making the fixture less often would save time. Only a fixture of the project: one
/// of a package cannot be changed. Nobody can say from the times alone whether the tests may
/// share it, so this is a question to the user and not advice.
pub fn wider(f: &Fixture, all: &[Fixture]) -> Option<Wider> {
    if f.library || f.count < 2 {
        return None;
    }
    let params = f.params.max(1);
    let per_module = f.modules.max(1) * params;
    let (scope, times) = if width(&f.scope) < width("module") && per_module < f.count { ("module", per_module) } else { ("session", params) };
    if width(&f.scope) >= width(scope) || times >= f.count {
        return None;
    }
    let saves = f.total() * (1.0 - times as f64 / f.count as f64);
    let blocked = f.uses.iter().find(|u| all.iter().any(|a| a.name == **u && width(&a.scope) < width(scope))).cloned();
    (saves >= WORTH).then_some(Wider { scope, times, saves, blocked })
}

/// A test with where its time went.
#[derive(Clone, Debug, PartialEq)]
pub struct Slow {
    pub id: String,
    pub seconds: f64,
    /// Setup, the test itself, teardown.
    pub phases: Option<[f64; 3]>,
    pub file: Option<PathBuf>,
    /// 1-based.
    pub line: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Times {
    /// The slowest first, as the other lists.
    pub tests: Vec<Slow>,
    pub fixtures: Vec<Fixture>,
    pub modules: Vec<ModuleTime>,
    pub setup: f64,
    pub call: f64,
    pub teardown: f64,
    pub import: f64,
}

impl Times {
    pub fn all(&self) -> f64 {
        self.setup + self.call + self.teardown + self.import
    }
}

pub fn times(tree: &TestTree) -> Times {
    let mut t = Times { fixtures: tree.fixtures.clone(), modules: tree.modules.clone(), ..Default::default() };
    for n in tree.nodes.iter().filter(|n| n.is_test && n.duration > 0.0) {
        // Without the phases (unittest) all of it is the test.
        let p = n.phases.unwrap_or([0.0, n.duration, 0.0]);
        t.setup += p[0];
        t.call += p[1];
        t.teardown += p[2];
        t.tests.push(Slow { id: n.id.clone(), seconds: n.duration, phases: n.phases, file: n.file.clone(), line: n.line });
    }
    t.tests.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    t.fixtures.sort_by(|a, b| b.total().total_cmp(&a.total()));
    t.modules.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    t.import = t.modules.iter().map(|m| m.seconds).sum();
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str, scope: &str, count: usize, modules: usize, setup: f64) -> Fixture {
        Fixture { name: name.into(), scope: scope.into(), file: "conftest.py".into(), count, modules, params: 1, setup, ..Default::default() }
    }

    #[test]
    fn a_wider_scope() {
        let all = [fixture("db", "function", 100, 4, 5.0), fixture("tmp_path", "function", 100, 4, 0.2)];
        assert_eq!(wider(&all[0], &all), Some(Wider { scope: "module", times: 4, saves: 5.0 * 0.96, blocked: None }));
        // One test in every module: only the session helps.
        assert_eq!(wider(&fixture("db", "function", 4, 4, 4.0), &all).map(|w| (w.scope, w.times)), Some(("session", 1)));
        assert_eq!(wider(&fixture("db", "module", 4, 4, 4.0), &all).map(|w| w.scope), Some("session"));
        assert_eq!(wider(&fixture("db", "session", 1, 4, 4.0), &all), None);
        // Fast, or not of the project.
        assert_eq!(wider(&fixture("db", "function", 100, 4, 0.05), &all), None);
        assert_eq!(wider(&Fixture { library: true, ..all[0].clone() }, &all), None);
        let uses = Fixture { uses: vec!["tmp_path".into()], ..all[0].clone() };
        assert_eq!(wider(&uses, &all).unwrap().blocked.as_deref(), Some("tmp_path"));
        // Every parameter needs a setup of its own.
        let params = Fixture { params: 50, ..fixture("db", "function", 100, 1, 10.0) };
        assert_eq!(wider(&params, &all).map(|w| w.times), Some(50));
    }

    #[test]
    fn the_numbers_of_a_run() {
        let mut tree = TestTree::new();
        for l in [
            r#"{"event":"module","id":"test_a.py","file":"/p/test_a.py","seconds":0.5}"#,
            r#"{"event":"module","id":"test_a.py","file":"/p/test_a.py","seconds":0.7}"#,
            r#"{"event":"finish","id":"test_a.py::fast","outcome":"passed","duration":0.1,"message":"","output":""}"#,
            r#"{"event":"finish","id":"test_a.py::slow","outcome":"failed","duration":3.0,"message":"","output":"","phases":[2.0,0.5,0.5]}"#,
        ] {
            assert!(tree.apply(l), "{l}");
        }
        let one = r#"{"event":"fixtures","fixtures":[{"name":"db","scope":"function","file":"c.py","line":3,"library":false,"uses":[],"count":2,"setup":1.0,"teardown":0.5,"slowest":0.6,"modules":1,"params":1}]}"#;
        assert!(tree.apply(one) && tree.apply(one));
        let t = times(&tree);
        assert_eq!(t.tests.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["test_a.py::slow", "test_a.py::fast"]);
        assert_eq!((t.setup, t.teardown, t.import), (2.0, 0.5, 0.7));
        assert!((t.call - 0.6).abs() < 1e-9);
        assert_eq!((t.fixtures.len(), t.fixtures[0].count, t.fixtures[0].total()), (1, 4, 3.0));
        assert_eq!(times(&TestTree::new()), Times::default());
    }

    /// The plugin under a real pytest, when this PC has one.
    #[test]
    fn a_real_run_tells_fixtures_apart() {
        let Some(python) = crate::discover_all(std::path::Path::new(".")).into_iter().map(|i| i.path).find(|p| crate::pytest::has_package(p, "pytest") == Some(true)) else {
            platform::skip_test("pytest", "a_real_run_tells_fixtures_apart");
            return;
        };
        let dir = std::env::temp_dir().join(format!("litebrisk-times-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let test = "import time, pytest\ntime.sleep(0.2)\n\n@pytest.fixture\ndef outer(inner):\n    time.sleep(0.05)\n    yield 1\n    time.sleep(0.1)\n\n@pytest.fixture(scope='module')\ndef inner():\n    time.sleep(1.0)\n    yield 2\n\n@pytest.mark.parametrize('n', [1, 2])\ndef test_x(outer, n):\n    time.sleep(0.02)\n";
        std::fs::write(dir.join("test_времени.py"), test).unwrap();
        let mut cmd = crate::Command { program: python, args: ["-m", "pytest", "-q", "-p", "no:cacheprovider"].map(String::from).to_vec(), cwd: dir.clone(), env: Default::default() };
        let events = crate::pytest::attach_runner(&mut cmd, crate::RunKind::Pytest).expect("the plugin is written");
        let out = cmd.to_std().output().unwrap();
        let mut tree = TestTree::new();
        for l in std::fs::read_to_string(&events).unwrap_or_default().lines() {
            tree.apply(l);
        }
        let t = times(&tree);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&events);
        let of = |name: &str| t.fixtures.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}: {}", String::from_utf8_lossy(&out.stdout))).clone();
        let (outer, inner) = (of("outer"), of("inner"));
        assert_eq!((outer.count, inner.count, outer.scope.as_str(), inner.scope.as_str()), (2, 1, "function", "module"));
        // The setup of `inner` is not in that of `outer`, nor its teardown.
        assert!(outer.setup >= 0.1 && outer.setup < inner.setup, "{outer:?} {inner:?}");
        assert!(outer.teardown >= 0.2 && inner.setup >= 1.0, "{outer:?} {inner:?}");
        assert!(!outer.library && outer.line == Some(4) && outer.uses == ["inner"], "{outer:?}");
        assert!(t.import >= 0.2 && t.tests.len() == 2, "{t:?}");
        assert!(t.tests[0].phases.is_some_and(|p| p[0] >= 1.0 && p[2] >= 0.1), "{:?}", t.tests);
    }
}
