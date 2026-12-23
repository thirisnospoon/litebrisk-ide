//! Runs cells in a real kernel. Needs a Python with ipykernel: `LITEBRISK_IDE_TEST_IPYKERNEL` (the
//! interpreter's path) or `python` on PATH when it has one; skipped otherwise.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use notebook::{output, Event, Kernel, Shown};

fn python() -> Option<PathBuf> {
    let has = |p: &PathBuf| {
        let mut c = std::process::Command::new(p);
        c.args(["-c", "import ipykernel, jupyter_client"]);
        platform::process::no_window(&mut c);
        c.output().is_ok_and(|o| o.status.success())
    };
    std::env::var_os("LITEBRISK_IDE_TEST_IPYKERNEL").map(PathBuf::from).into_iter().chain([platform::python::Layout::host().default_python()]).find(has)
}

/// Collects events until `done` holds for them, or panics after `secs`.
fn wait(k: &mut Kernel, secs: u64, mut done: impl FnMut(&[Event]) -> bool) -> Vec<Event> {
    let start = Instant::now();
    let mut all = Vec::new();
    while start.elapsed() < Duration::from_secs(secs) {
        all.extend(k.events());
        if done(&all) {
            return all;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out; events so far: {all:#?}");
}

fn done_of(ev: &[Event], id: u64) -> Option<String> {
    ev.iter().find_map(|e| match e {
        Event::Done { id: i, status } if *i == id => Some(status.clone()),
        _ => None,
    })
}

fn outputs_of(ev: &[Event], id: u64) -> Vec<serde_json::Value> {
    let mut v = Vec::new();
    for e in ev {
        if let Event::Output { id: i, output } = e {
            if *i == id {
                output::append(&mut v, output.clone());
            }
        }
    }
    v
}

#[test]
fn runs_cells_in_a_kernel() {
    let Some(py) = python() else {
        platform::skip_test("ipykernel", "runs_cells_in_a_kernel");
        return;
    };
    let dir = std::env::temp_dir().join(format!("litebrisk-nb-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut k = Kernel::start(&py, &dir, &HashMap::new()).unwrap();
    let ev = wait(&mut k, 120, |e| e.iter().any(|e| matches!(e, Event::Ready(_) | Event::Fail(_) | Event::Missing(_) | Event::Exited(_))));
    assert!(ev.iter().any(|e| matches!(e, Event::Ready(_))), "{ev:#?}");

    // Variables live between cells; the last expression is the result; print goes to stdout.
    k.execute(1, "x = 40\nprint('hello')").unwrap();
    k.execute(2, "x + 2").unwrap();
    let ev = wait(&mut k, 60, |e| done_of(e, 2).is_some());
    assert_eq!(done_of(&ev, 1).as_deref(), Some("ok"));
    assert_eq!(done_of(&ev, 2).as_deref(), Some("ok"));
    assert!(ev.contains(&Event::Started { id: 2, count: Some(2) }), "{ev:#?}");
    assert_eq!(outputs_of(&ev, 1).iter().map(output::show).collect::<Vec<_>>(), vec![Shown::Text { text: "hello\n".into(), err: false }]);
    assert_eq!(outputs_of(&ev, 2).iter().map(output::show).collect::<Vec<_>>(), vec![Shown::Text { text: "42".into(), err: false }]);

    // Ready for a debugger: it listens, and each cell's file holds its code. Asking leaves
    // the notebook's variables and counts alone.
    k.debug(2, &[(1, "x = 40\nprint('hello')".into()), (2, "x + 2".into())]).unwrap();
    let ev = wait(&mut k, 60, |e| e.iter().any(|e| matches!(e, Event::Debug { .. } | Event::DebugFail { .. })));
    let Some(Event::Debug { id: 2, port, files }) = ev.iter().find(|e| matches!(e, Event::Debug { .. })) else { panic!("{ev:#?}") };
    std::net::TcpStream::connect(("127.0.0.1", *port)).unwrap();
    assert_eq!(files.iter().map(|(id, p)| (*id, std::fs::read_to_string(p).unwrap())).collect::<Vec<_>>(), [(1, "x = 40\nprint('hello')".into()), (2, "x + 2".into())]);
    k.execute(9, "'prepare' in dir(), 'debugpy' in dir(), len(In)").unwrap();
    let ev = wait(&mut k, 60, |e| done_of(e, 9).is_some());
    assert_eq!(outputs_of(&ev, 9).iter().map(output::show).collect::<Vec<_>>(), vec![Shown::Text { text: "(False, False, 4)".into(), err: false }]);

    // What the running kernel knows: attributes and the keys of a table.
    k.execute(10, "class Table:\n    def __init__(self): self.city = 1\n    def _ipython_key_completions_(self): return ['temp max']\nt = Table()").unwrap();
    k.complete(1, "x\nt.ci", 6).unwrap();
    k.complete(2, "t[\"te\"]", 5).unwrap();
    let ev = wait(&mut k, 60, |e| e.iter().filter(|e| matches!(e, Event::Complete { .. })).count() == 2);
    let names = |id: u64| ev.iter().find_map(|e| matches!(e, Event::Complete { id: i, .. } if *i == id).then(|| e.clone())).unwrap();
    let Event::Complete { start: 4, end: 6, items, .. } = names(1) else { panic!("{ev:#?}") };
    assert_eq!(items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), ["city"]);
    let Event::Complete { start: 3, end: 5, items, .. } = names(2) else { panic!("{ev:#?}") };
    assert_eq!(items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), ["temp max"]);

    // A value without a cell: the helper's namespace is not the notebook's.
    let helper = "import json\ndef evaluate(code, ns, name):\n    exec(code, ns)\n    return {'x': ns['x'], 'name': name}";
    k.evaluate(3, "x += 1", helper).unwrap();
    k.evaluate(4, "x +", helper).unwrap();
    k.execute(11, "x -= 1\n'helper' in dir(), 'evaluate' in dir()").unwrap();
    let ev = wait(&mut k, 60, |e| done_of(e, 11).is_some());
    assert!(ev.contains(&Event::Value { id: 3, value: serde_json::json!({"x": 41, "name": "<cell>"}) }), "{ev:#?}");
    assert!(ev.iter().any(|e| matches!(e, Event::Value { id: 4, value } if value["text"].as_str().unwrap().starts_with("SyntaxError"))), "{ev:#?}");
    assert_eq!(outputs_of(&ev, 11).iter().map(output::show).collect::<Vec<_>>(), vec![Shown::Text { text: "(False, False)".into(), err: false }]);

    // An error stops the cells queued after it.
    k.execute(3, "1/0").unwrap();
    k.execute(4, "print('not run')").unwrap();
    let ev = wait(&mut k, 60, |e| done_of(e, 4).is_some());
    assert_eq!(done_of(&ev, 3).as_deref(), Some("error"));
    assert_eq!(done_of(&ev, 4).as_deref(), Some("aborted"));
    match outputs_of(&ev, 3).iter().map(output::show).next() {
        Some(Shown::Error { head, traceback }) => {
            assert_eq!(head, "ZeroDivisionError: division by zero");
            assert!(!traceback.contains('\u{1b}'), "{traceback}");
        }
        other => panic!("{other:?}"),
    }
    assert!(outputs_of(&ev, 4).is_empty());

    // Interrupt stops a long cell; the kernel and its variables stay.
    k.execute(5, "import time\nfor _ in range(600): time.sleep(0.1)").unwrap();
    wait(&mut k, 30, |e| e.iter().any(|e| matches!(e, Event::Started { id: 5, .. })));
    std::thread::sleep(Duration::from_millis(500));
    k.interrupt().unwrap();
    let ev = wait(&mut k, 30, |e| done_of(e, 5).is_some());
    assert_eq!(done_of(&ev, 5).as_deref(), Some("error"));
    assert!(
        matches!(outputs_of(&ev, 5).iter().map(output::show).next_back(), Some(Shown::Error { head, .. }) if head.starts_with("KeyboardInterrupt")),
        "{ev:#?}"
    );
    k.execute(6, "x").unwrap();
    let ev = wait(&mut k, 30, |e| done_of(e, 6).is_some());
    assert_eq!(outputs_of(&ev, 6).iter().map(output::show).collect::<Vec<_>>(), vec![Shown::Text { text: "40".into(), err: false }]);

    // A picture from matplotlib, when it is installed.
    k.execute(7, "try:\n    import matplotlib.pyplot as plt\n    plt.plot([1, 2, 3]); plt.show()\nexcept ImportError:\n    print('no matplotlib')").unwrap();
    let ev = wait(&mut k, 120, |e| done_of(e, 7).is_some());
    let shown: Vec<Shown> = outputs_of(&ev, 7).iter().map(output::show).collect();
    if shown != vec![Shown::Text { text: "no matplotlib\n".into(), err: false }] {
        assert!(matches!(shown.as_slice(), [Shown::Png(b)] if b.starts_with(b"\x89PNG")), "{shown:?}");
    }

    // Restart: a fresh kernel without the variables.
    k.restart().unwrap();
    wait(&mut k, 120, |e| e.contains(&Event::Restarted));
    k.execute(8, "'x' in dir()").unwrap();
    let ev = wait(&mut k, 30, |e| done_of(e, 8).is_some());
    assert_eq!(outputs_of(&ev, 8).iter().map(output::show).collect::<Vec<_>>(), vec![Shown::Text { text: "False".into(), err: false }]);

    drop(k);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn says_when_ipykernel_is_missing() {
    // The bare interpreter of the test venv's base, if it lacks ipykernel; else any python
    // without it on PATH.
    let lacks = |p: &PathBuf| {
        let mut c = std::process::Command::new(p);
        c.args(["-c", "import sys\ntry:\n import ipykernel\nexcept ImportError:\n sys.exit(0)\nsys.exit(1)"]);
        platform::process::no_window(&mut c);
        c.output().is_ok_and(|o| o.status.success())
    };
    let Some(py) = std::env::var_os("LITEBRISK_IDE_TEST_PYTHON_NO_IPYKERNEL").map(PathBuf::from).into_iter().chain([platform::python::Layout::host().default_python()]).find(lacks)
    else {
        platform::skip_test("python without ipykernel", "says_when_ipykernel_is_missing");
        return;
    };
    let mut k = Kernel::start(&py, &std::env::temp_dir(), &HashMap::new()).unwrap();
    let ev = wait(&mut k, 30, |e| e.iter().any(|e| matches!(e, Event::Exited(_))));
    assert!(ev.contains(&Event::Missing("ipykernel".into())), "{ev:#?}");
}
