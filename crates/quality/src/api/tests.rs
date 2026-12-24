use super::*;

fn package(files: &[(&str, &str)]) -> Package {
    Package::read(&files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect(), &["pkg/_fast.cp312-win_amd64.pyd".to_string()])
}

fn report(old: &[(&str, &str)], new: &[(&str, &str)], code: &str) -> Report {
    let (old, new) = (package(old), package(new));
    compare(&old, &new, &[("a.py".to_string(), read_uses(code, old.roots()))])
}

fn found(r: &Report) -> Vec<(Severity, usize, &str, &str)> {
    r.findings.iter().map(|f| (f.severity, f.line, f.path.as_str(), f.text.as_str())).collect()
}

const OLD: &[(&str, &str)] = &[
    ("pkg/__init__.py", "from ._client import Client, get as fetch\nfrom . import tools\nfrom .errors import *\n__all__ = ['Client', 'fetch', 'tools']\n"),
    (
        "pkg/_client.py",
        "from .base import Base\nclass Client(Base):\n    limit = 5\n    def __init__(self, url, timeout=5):\n        self.url = url\n    def send(self, data, retries=3): ...\n    def close(self): ...\n    @property\n    def alive(self): ...\ndef get(url, params=None, verify=True) -> Client: ...\n",
    ),
    ("pkg/base.py", "class Base:\n    def hello(self, name): ...\n    def on_event(self, event): ...\n"),
    ("pkg/tools.py", "def join_all(a, b): ...\ndef split(a, sep=','): ...\ndef old(x): ...\nasync def wait(): ...\n"),
    ("pkg/errors.py", "class PkgError(Exception): ...\n"),
    ("pkg/lazy.py", "def __getattr__(name): ...\n"),
];

#[test]
fn what_an_update_breaks() {
    let new: &[(&str, &str)] = &[
        OLD[0],
        (
            "pkg/_client.py",
            "from .base import Base\nclass Client(Base):\n    limit = 5\n    def __init__(self, url, *, timeout=10):\n        self.url = url\n    def send(self, data, *, tries=3): ...\n    @property\n    def alive(self): ...\ndef get(url, verify=True, params=None) -> Client: ...\n",
        ),
        ("pkg/base.py", "class Base:\n    def hello(self, name, loud): ...\n    def on_event(self, event, context): ...\n"),
        ("pkg/tools.py", "import warnings\ndef joinall(a, b): ...\ndef split(a, sep=None): ...\ndef old(x):\n    warnings.warn('use new()', DeprecationWarning)\ndef wait(): ...\n"),
        ("pkg/errors.py", ""),
        OLD[5],
    ];
    let code = "\
import pkg
from pkg import Client, fetch, tools
from pkg import PkgError

c = Client('é', 3)
Client('x')
c.send(1, retries=2)
c.send(1)
c.close()
c.hello('a')
with fetch('u', {}) as r:
    r.close()
pkg.tools.join_all(1, 2)
tools.split('a')
tools.old(1)
await tools.wait()
c.url, c.limit, c.alive
class Mine(Client):
    def on_event(self, event):
        self.close()
        self.own()
    def own(self): ...
def f(x: Client, c):
    x.close()
    c.close()
";
    let r = report(OLD, new, code);
    use Severity::*;
    assert_eq!(
        found(&r),
        [
            (Breaks, 2, "pkg.PkgError", "is gone"),
            (Breaks, 4, "pkg.Client", "'timeout' can be given by name only"),
            (Breaks, 6, "pkg.Client.send", "the parameter 'retries' is gone"),
            (Breaks, 8, "pkg.Client.close", "is gone"),
            (Breaks, 9, "pkg.Client.hello", "'loud' has to be given"),
            (Breaks, 11, "pkg.fetch.close", "is gone"),
            (Breaks, 12, "pkg.tools.join_all", "is gone; perhaps it is 'joinall' now"),
            (Breaks, 15, "pkg.tools.wait", "is not async any more: it cannot be awaited"),
            (Breaks, 19, "pkg.Client.close", "is gone"),
            (Breaks, 23, "pkg.Client.close", "is gone"),
            (Changes, 5, "pkg.Client", "'timeout' is 10 when it is not given, it was 5"),
            (Changes, 10, "pkg.fetch", "argument 2 is 'verify' now, it was 'params'"),
            (Changes, 13, "pkg.tools.split", "'sep' is None when it is not given, it was ','"),
            (Changes, 18, "pkg.Client.on_event", "overridden here; it is called with (event, context) now, it was (event)"),
            (Warns, 14, "pkg.tools.old", "may warn that it goes away: use new()"),
        ]
    );
    assert!(r.unseen.is_empty(), "{:?}", r.unseen);
    let removed: Vec<&str> = r.removed.iter().map(|c| c.path.as_str()).collect();
    assert!(removed.contains(&"pkg.Client.close") && removed.contains(&"pkg.tools.join_all"), "{removed:?}");
    assert!(r.changed.iter().any(|c| c.path == "pkg.fetch" && c.text == "(url, params=None, verify=True) → (url, verify=True, params=None)"), "{:?}", r.changed);
    assert_eq!(r.added, ["pkg.tools.joinall"]);
}

#[test]
fn the_same_version_says_nothing() {
    let r = report(OLD, OLD, "import pkg\npkg.Client(1, 2, 3)\npkg.nothing.at_all\npkg.Client(1).send()\npkg.fetch(1).send(2)\n");
    assert_eq!((found(&r), r.removed.len(), r.changed.len(), r.added.len()), (vec![], 0, 0, 0));
}

#[test]
fn what_cannot_be_seen_is_said() {
    let r = report(OLD, OLD, "from pkg._fast import run\nfrom pkg.lazy import x\nfrom pkg import *\nimport other\nother.pkg.x\nrun(1)\n");
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    let unseen: Vec<(usize, &str)> = r.unseen.iter().map(|(_, l, w)| (*l, w.as_str())).collect();
    assert_eq!(unseen, [(0, "pkg._fast.run"), (1, "pkg.lazy.x"), (2, "from pkg import *"), (5, "pkg._fast.run")]);
}

#[test]
fn a_name_that_moved_and_a_module_that_went() {
    let old = &[("p/__init__.py", ""), ("p/a.py", "class Engine:\n    def go(self): ...\n"), ("p/gone.py", "X = 1\n")];
    let new = &[("p/__init__.py", ""), ("p/a.py", ""), ("p/b.py", "class Engine:\n    def go(self): ...\n")];
    let r = report(old, new, "from p.a import Engine\nimport p.gone\np.gone.X\nEngine().go()\n");
    assert_eq!(
        found(&r),
        [
            (Severity::Breaks, 0, "p.a.Engine", "is gone; there is p.b.Engine now"),
            (Severity::Breaks, 1, "p.gone", "is gone"),
            (Severity::Breaks, 2, "p.gone", "is gone"),
            (Severity::Breaks, 3, "p.a.Engine", "is gone; there is p.b.Engine now"),
        ]
    );
}

#[test]
fn stubs_overloads_and_dataclasses() {
    let old = &[("p/__init__.pyi", "from typing import overload\n@overload\ndef f(a: int) -> int: ...\n@overload\ndef f(a: str, b: int) -> str: ...\n"), ("p/__init__.py", "def f(*a): ...\n"), ("p/d.py", "from dataclasses import dataclass\n@dataclass\nclass D:\n    a: int\n    b: int = 1\n")];
    let new = &[("p/__init__.pyi", "def f(a: int) -> int: ...\n"), ("p/d.py", "from dataclasses import dataclass\n@dataclass(frozen=True)\nclass D:\n    a: int\n    c: int\n")];
    let r = report(old, new, "import p\nfrom p.d import D\np.f('x', 1)\nD(1)\nD(1, b=2)\nD(*x)\n");
    assert_eq!(found(&r), [(Severity::Breaks, 3, "p.d.D", "'c' has to be given"), (Severity::Breaks, 4, "p.d.D", "the parameter 'b' is gone")]);
}

#[test]
fn broken_and_deep_files() {
    let deep = format!("import p\nx = {}1{}\n", "(".repeat(3000), ")".repeat(3000));
    let chain = format!("import p\np{}\n", ".a()".repeat(5000));
    for code in ["import p\np.f(", "from p import (", &deep, &chain, "import p\nclass (p.X):\n", ""] {
        report(&[("p.py", "def f(: ...\nclass")], &[("p.py", "")], code);
    }
    let round = &[("p/__init__.py", "from .a import x\n"), ("p/a.py", "from . import x\n"), ("p/c.py", "class A(B): ...\nclass B(A): ...\n")];
    let r = report(round, round, "from p import x\nfrom p.c import A\nA().z\n");
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}
