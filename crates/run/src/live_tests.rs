//! These need `python` on PATH and are skipped without it.

use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Duration;

struct Run {
    live: Live,
    rx: Receiver<Event>,
    dir: PathBuf,
    id: u64,
}

impl Run {
    fn start(name: &str) -> Option<Run> {
        let dir = std::env::temp_dir().join(format!("litebrisk live жук {name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A file named like a standard module must not stop the process from starting.
        std::fs::write(dir.join("types.py"), "raise SystemExit('shadowed')\n").unwrap();
        let (tx, rx) = channel();
        let Ok(live) = Live::start(&platform::python::Layout::host().default_python(), &dir, move |e| drop(tx.send(e))) else {
            platform::skip_test("python", name);
            return None;
        };
        Some(Run { live, rx, dir, id: 0 })
    }

    fn next(&self) -> Event {
        self.rx.recv_timeout(Duration::from_secs(20)).expect("an answer")
    }

    fn send(&mut self, code: &str) {
        self.id += 1;
        self.live.run(self.id, code, &self.dir.join("scratch.py"));
    }

    /// The lines of one run, and how it ended.
    fn run(&mut self, code: &str) -> (BTreeMap<usize, Line>, Event) {
        self.send(code);
        let mut all = BTreeMap::new();
        loop {
            match self.next() {
                Event::Lines { id, lines, .. } => {
                    assert_eq!(id, self.id);
                    all.extend(lines.into_iter().map(|l| (l.line, l)));
                }
                e => return (all, e),
            }
        }
    }

    fn texts(&mut self, code: &str) -> Vec<(usize, String)> {
        let (lines, end) = self.run(code);
        assert!(matches!(end, Event::Done { clean: true, .. }), "{end:?}");
        lines.into_values().map(|l| (l.line, l.text)).collect()
    }
}

fn at(line: usize, text: &str) -> (usize, String) {
    (line, text.to_string())
}

#[test]
fn values_of_lines() {
    let Some(mut r) = Run::start("values") else { return };
    // Assignments, expressions, unpacking, prints; a constant is on the line already.
    let t = r.texts("\"\"\"doc\"\"\"\nx = 5\ny = x * 2\ny + 1\na, b = divmod(7, 2)\nprint('hi', a)\nprint('no end', end='')\n[].append(1)\ny += 1\n");
    assert_eq!(t, [at(2, "10"), at(3, "11"), at(4, "(3, 1)"), at(5, "hi 3"), at(6, "no end"), at(8, "11")]);
    // Loops and functions: several values of one line, the last one and the count.
    let t = r.texts("def sq(n):\n    return n * n\nfor i in range(100):\n    v = sq(i)\nfor a, (b, c) in [(1, (2, 3))]:\n    pass\n");
    assert_eq!(t[0], at(1, "0 | 1 | 4 | 9 | 16 | … | 9801  ×100"));
    assert_eq!(t[1], at(2, "0 | 1 | 2 | 3 | 4 | … | 99  ×100"));
    assert_eq!(t[3], at(4, "(1, 2, 3)"));
    // Unicode, tabs, Windows line ends, generators, async and classes.
    let t = r.texts("s = 'жук' + '🐛'\r\nif s:\r\n\tn = len(s)\r\n");
    assert_eq!(t, [at(0, "'жук🐛'"), at(2, "4")]);
    let t = r.texts("from __future__ import annotations\nimport asyncio\ndef g():\n    yield 1 + 1\nlist(g())\nasync def f():\n    return 3\nasyncio.run(f())\n");
    assert_eq!(t, [at(3, "2"), at(4, "[2]"), at(6, "3"), at(7, "3")]);
    let t = r.texts("import enum, dataclasses\nclass C(enum.Enum):\n    A = 1 + 1\n@dataclasses.dataclass\nclass D:\n    x: int = 0\n    def __repr__(self):\n        me = self\n        return 'D!'\nD(3)\nC.A.value\n");
    assert_eq!(t, [at(2, "2"), at(9, "D!"), at(10, "2")], "a repr in the file does not show its own lines");
    assert_eq!(r.texts(""), []);
    // Every run starts anew.
    assert_eq!(r.texts("'x' in dir(), __name__, __file__.endswith('scratch.py')"), [at(0, "(False, '__main__', True)")]);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn errors_and_odd_programs() {
    let Some(mut r) = Run::start("errors") else { return };
    let (lines, end) = r.run("def f(x):\n    return 1 / x\nf(1)\nf(0)\nprint('never')\n");
    assert!(matches!(end, Event::Done { .. }));
    assert!(lines[&1].error && lines[&1].text == "ZeroDivisionError: division by zero", "{lines:?}");
    assert!(lines[&1].full.contains("return 1 / x") && lines[&1].full.contains("line 4, in <module>"), "{}", lines[&1].full);
    assert!(!lines[&1].full.contains("_execute"), "no frames of the mode itself: {}", lines[&1].full);
    assert!(!lines.contains_key(&4));
    let (lines, end) = r.run("x = 1 + 1\ny = = 2");
    assert!(lines.is_empty());
    assert!(matches!(end, Event::Syntax { line: 1, .. }), "{end:?}");
    assert!(matches!(r.run("x = '\0'").1, Event::Syntax { .. }));
    let (lines, _) = r.run("name = input('who? ')");
    assert!(lines[&0].error && lines[&0].text.contains("input()"), "{lines:?}");
    assert_eq!(r.texts("import sys\nsys.stdin.read()\nfor l in sys.stdin: print(l)\nsys.exit()\n1 + 1"), [at(1, "''")]);
    // A value that cannot be shown, one that is huge, output of C code and child processes.
    let t = r.texts("class B:\n    def __repr__(self): raise ValueError\nB()\nbig = list(range(10**6))\nt = 'a' * 10**6\nn = 10 ** 10**5\nimport os\nos.system('echo hello')\nos.write(1, b'raw')\n");
    assert_eq!(t[0], at(2, "<repr failed: ValueError>"));
    assert!(t[1].1.starts_with("[0, 1, 2") && t[1].1.ends_with("29, ...]"), "{:?}", t[1]);
    assert!(t[2].1.chars().count() < 400);
    assert_eq!(t[3], at(5, "int of 332193 bits"));
    // The surroundings are put back.
    assert_eq!(r.texts("import os, sys\nos.environ['LIVE_X'] = str(1)\nos.chdir('/')\nsys.path.clear()")[0], at(1, "'1'"));
    let here = r.dir.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(r.texts(&format!("import os\nos.environ.get('LIVE_X', 0), os.getcwd().endswith('{here}')")), [at(1, "(0, True)")]);
    // A module beside the file is read again after it changed.
    std::fs::write(r.dir.join("helper_mod.py"), "A = 1\n").unwrap();
    assert_eq!(r.texts("import helper_mod\nhelper_mod.A"), [at(1, "1")]);
    std::fs::write(r.dir.join("helper_mod.py"), "A = 22\n").unwrap();
    assert_eq!(r.texts("import helper_mod\nhelper_mod.A"), [at(1, "22")]);
    // A thread that goes on asks for a new process.
    let (_, end) = r.run("import threading, time\nthreading.Thread(target=time.sleep, args=(30,), daemon=True).start()");
    assert!(matches!(end, Event::Done { clean: false, .. }), "{end:?}");
    // A crash.
    r.send("import os\nx = 1 + 1\nos._exit(3)");
    while !matches!(r.next(), Event::Exited(_)) {}
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn an_endless_loop_shows_where_it_is_and_can_be_stopped() {
    let Some(mut r) = Run::start("loop") else { return };
    r.send("import subprocess, sys\np = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\nn = 0\nwhile True:\n    n += 1\n");
    let mut seen = false;
    for _ in 0..8 {
        if let Event::Lines { lines, at: Some(3 | 4), .. } = r.next() {
            seen |= lines.iter().any(|l| l.line == 4 && l.text.contains('×'));
        }
        if seen {
            break;
        }
    }
    assert!(seen);
    assert!(r.live.memory().is_some_and(|m| m > 1 << 20));
    // Dropping the process stops it with what it started, which had its pipes too.
    let t0 = std::time::Instant::now();
    let Run { live, rx, dir, .. } = r;
    drop(live);
    while rx.recv_timeout(Duration::from_secs(5)).is_ok() {}
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}
