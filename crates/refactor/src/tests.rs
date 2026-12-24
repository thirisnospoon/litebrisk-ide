use super::*;
use futures::executor::block_on;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// A project on the disk for one test, removed at its end.
pub struct Tmp {
    pub root: PathBuf,
    files: Vec<String>,
}

impl Tmp {
    /// `files`: `== name` lines followed by the text.
    pub fn new(name: &str, files: &str) -> Tmp {
        let root = std::env::temp_dir().join(format!("litebrisk-refactor-{}-{name} \u{444}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut all = Vec::new();
        for part in files.split("== ").skip(1) {
            let (name, text) = part.split_once('\n').unwrap();
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            all.push(name.to_string());
        }
        all.sort();
        Tmp { root, files: all }
    }

    pub fn project(&self) -> Project {
        self.project_with(Vec::new())
    }

    pub fn project_with(&self, open: Vec<(PathBuf, String)>) -> Project {
        Project::new(&self.root, &self.files, &[], open, None, Arc::new(AtomicBool::new(false)))
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The file and byte of `mark` in `file`.
fn at(p: &Project, file: &str, mark: &str) -> (usize, usize) {
    let f = p.file(&p.root().join(file)).unwrap();
    let text = &p.module(f).unwrap().text;
    (f, text.find(mark).unwrap_or_else(|| panic!("{mark} in {file}")))
}

struct Renamed {
    changes: Vec<Change>,
    maybe: Vec<(String, Why)>,
    relatives: Relatives,
    conflicts: Vec<Conflict>,
}

impl Renamed {
    fn after(&self, file: &str) -> &str {
        self.changes.iter().find(|c| c.path.ends_with(Path::new(file))).map_or("", |c| &c.after)
    }
}

fn rename_with(p: &Project, types: Option<&dyn Types>, file: &str, mark: &str, new: &str, whole: bool) -> Renamed {
    let (f, b) = at(p, file, mark);
    let finder = Finder { project: p, types };
    let t = block_on(finder.target(f, b)).unwrap_or_else(|| panic!("nothing at {mark}"));
    let relatives = block_on(finder.relatives(&t));
    let found = block_on(finder.find(&t, whole));
    let conflicts = conflicts(p, &t, &found, new);
    let maybe = found
        .uses
        .iter()
        .filter_map(|u| {
            let m = p.module(u.file)?;
            let line = m.text[..u.range.start].matches('\n').count();
            Some((format!("{}:{}", p.rel(u.file), line + 1), u.why?))
        })
        .collect();
    let sure: Vec<Use> = found.uses.into_iter().filter(|u| u.why.is_none()).collect();
    let changes = changes(p, &edits(&sure, t.name(), new)).unwrap();
    Renamed { changes, maybe, relatives, conflicts }
}

fn rename(tmp: &Tmp, file: &str, mark: &str, new: &str) -> Renamed {
    rename_with(&tmp.project(), None, file, mark, new, true)
}

const SHAPES: &str = "\
== pkg/__init__.py
from .base import Shape as Shape, make
from .round import Circle

__all__ = ['Shape', \"make\"]
__all__ += ['Circle']
== pkg/base.py
from __future__ import annotations
from abc import ABC, abstractmethod


class Shape(ABC):
    @abstractmethod
    def area(self, unit=1): ...

    @property
    def size(self) -> int:
        return self._size

    @size.setter
    def size(self, value: 'int'):
        self._size = value

    def twice(self):
        return f'{self.area() * 2} {self.size!r}'


def make(kind: str = 'x', *, sides=3) -> 'Shape':
    \"\"\"Makes one.

    Args:
        kind: what kind
        sides: how many
    \"\"\"
    return Shape()
== pkg/round.py
from pkg import base
from .base import Shape as S


class Circle(S):
    async def area(self, unit=2):
        return super().area(unit=unit)

    size = 5


class Ring(Circle, base.Shape):
    def area(self, unit=3):
        return Circle.area(self, unit=unit) + self.size
== main.py
import pkg.base
from pkg import *
from pkg import make as build, Circle

c = Circle()
print(c.area(unit=1), pkg.base.make('a', sides=4), make(kind='b'))
build(kind='c', sides=5)
Circle().area(unit=5)
Shape.area(c)
getattr(c, 'area')
";

#[test]
fn a_method_changes_with_its_overrides_and_base() {
    let t = Tmp::new("method", SHAPES);
    let r = rename(&t, "pkg/round.py", "area(self, unit=3)", "surface");
    assert_eq!(r.relatives.others, ["Shape.area", "Circle.area"]);
    assert_eq!(r.after("pkg/base.py").matches("surface").count(), 2);
    let round = r.after("pkg/round.py");
    assert!(round.contains("async def surface(self, unit=2)") && round.contains("super().surface(unit=unit)") && round.contains("Circle.surface(self"), "{round}");
    let main = r.after("main.py");
    assert!(main.contains("Circle().surface(unit=5)") && main.contains("Shape.surface(c)") && main.contains("c.area(unit=1)"), "{main}");
    assert_eq!(r.maybe, [("main.py:6".into(), Why::NoType), ("main.py:10".into(), Why::String)]);
    // Only below.
    let r = rename_with(&t.project(), None, "pkg/round.py", "area(self, unit=3)", "surface", false);
    assert_eq!((r.after("pkg/base.py"), r.after("pkg/round.py").matches("surface").count()), ("", 1));
}

#[test]
fn a_property_with_its_setter() {
    let t = Tmp::new("property", SHAPES);
    let r = rename(&t, "pkg/base.py", "size(self) -> int", "extent");
    let base = r.after("pkg/base.py");
    assert!(base.contains("@extent.setter\n    def extent(self, value") && base.contains("{self.extent!r}") && base.contains("self._size"), "{base}");
    assert!(r.after("pkg/round.py").contains("extent = 5") && r.after("pkg/round.py").contains("+ self.extent"));
    let r = rename(&t, "pkg/base.py", "size(self) -> int", "twice");
    assert!(matches!(&r.conflicts[..], [Conflict::InClass { class, .. }] if class == "Shape"), "{:?}", r.conflicts);
}

#[test]
fn a_function_through_imports_and_all() {
    let t = Tmp::new("function", SHAPES);
    // From a use in another file, through the package.
    let r = rename(&t, "main.py", "make as build", "create");
    assert_eq!(r.after("pkg/__init__.py"), "from .base import Shape as Shape, create\nfrom .round import Circle\n\n__all__ = ['Shape', \"create\"]\n__all__ += ['Circle']\n");
    let main = r.after("main.py");
    assert!(main.contains("import create as build") && main.contains("pkg.base.create('a'") && main.contains(" create(kind='b')") && main.contains("\nbuild("), "{main}");
    let r = rename(&t, "pkg/base.py", "Shape(ABC)", "Figure");
    assert!(r.after("pkg/__init__.py").starts_with("from .base import Figure as Figure, make\n"));
    assert!(r.after("pkg/base.py").contains("-> 'Figure'") && r.after("pkg/round.py").contains("import Figure as S") && r.after("pkg/round.py").contains("base.Figure)"));
    assert!(r.after("main.py").contains("Figure.area(c)"));
    let r = rename(&t, "pkg/base.py", "make(kind", "Shape");
    assert!(r.conflicts.iter().any(|c| matches!(c, Conflict::InModule { .. })));
}

#[test]
fn a_parameter_with_its_keyword_arguments() {
    let t = Tmp::new("param", SHAPES);
    let r = rename(&t, "pkg/base.py", "kind: str", "form");
    let base = r.after("pkg/base.py");
    assert!(base.contains("make(form: str") && base.contains("        form: what kind"), "{base}");
    let main = r.after("main.py");
    assert!(main.contains("make(form='b')") && main.contains("build(form='c', sides=5)"), "{main}");
    let r = rename(&t, "pkg/round.py", "unit=3", "measure");
    assert_eq!(r.relatives.others, ["Shape.area", "Circle.area"]);
    let round = r.after("pkg/round.py");
    assert!(round.contains("area(self, measure=2):\n        return super().area(measure=measure)") && round.contains("Circle.area(self, measure=measure)"), "{round}");
    assert!(r.after("pkg/base.py").contains("area(self, measure=1)") && r.after("main.py").contains("Circle().area(measure=5)"));
    assert_eq!(r.maybe, [("main.py:6".into(), Why::NoType)]);
}

#[test]
fn a_name_of_two_origins_stays() {
    let t = Tmp::new(
        "mixed",
        "== slow.py\ndef load(): ...\n== user.py\ntry:\n    from fast import load\nexcept ImportError:\n    from slow import load\n\nload()\n== again.py\nfrom user import load\n== local.py\ndef f():\n    from slow import load\n    return load()\n\n\ndef load(): ...\n",
    );
    let r = rename(&t, "slow.py", "load", "read");
    assert_eq!(r.after("user.py"), "try:\n    from fast import load\nexcept ImportError:\n    from slow import read as load\n\nload()\n");
    assert_eq!(r.after("again.py"), "");
    assert_eq!(r.after("local.py"), "def f():\n    from slow import read\n    return read()\n\n\ndef load(): ...\n");
}

#[test]
fn a_file_that_gets_the_name_from_elsewhere_too() {
    let t = Tmp::new("fallback", "== a.py\ntry:\n    from fast import dumps\nexcept ImportError:\n    def dumps(x): ...\n== b.py\nfrom a import dumps\ndumps(1)\n");
    let r = rename(&t, "a.py", "dumps(x)", "encode");
    let a = r.after("a.py");
    assert!(a.contains("from fast import dumps as encode") && a.contains("def encode(x)"), "{a}");
    assert_eq!(r.after("b.py"), "from a import encode\nencode(1)\n");
}

#[test]
fn multiple_inheritance_brings_the_second_base() {
    let t = Tmp::new(
        "diamond",
        "== a.py\nclass Left:\n    def run(self): ...\n\nclass Right:\n    def run(self): ...\n\nclass Alone:\n    def run(self): ...\n\nclass Mixin:\n    def go(self):\n        self.run()\n\nclass Both(Mixin, Left, Right):\n    class Inner:\n        def run(self): ...\n",
    );
    let r = rename(&t, "a.py", "run", "start");
    let a = r.after("a.py");
    assert_eq!(a.matches("start").count(), 3, "{a}");
    assert!(a.contains("Alone:\n    def run") && a.contains("self.start()") && a.contains("Inner:\n        def run"));
    assert_eq!(r.relatives.others, ["Right.run"]);
}

#[test]
fn a_protocol_is_only_a_possible_relative() {
    let t = Tmp::new(
        "protocol",
        "== a.py\nfrom typing import Protocol\n\nclass Runs(Protocol):\n    def run(self) -> None: ...\n\nclass Job:\n    def run(self) -> None: ...\n\nclass Other:\n    def walk(self): ...\n\nclass Explicit(Runs):\n    def run(self) -> None: ...\n",
    );
    let r = rename(&t, "a.py", "run(self) -> None: ...\n\nclass Other", "start");
    assert_eq!((r.after("a.py").matches("start").count(), r.maybe), (1, vec![("a.py:4".into(), Why::Shape)]));
    let r = rename(&t, "a.py", "run(self)", "start");
    assert_eq!((r.after("a.py").matches("start").count(), r.maybe), (2, vec![("a.py:7".into(), Why::Shape)]));
}

#[test]
fn fields_slots_and_patterns() {
    let t = Tmp::new(
        "fields",
        "== a.py\nfrom dataclasses import dataclass\n\n@dataclass\nclass P:\n    __slots__ = ('x', 'y')\n    x: int\n    y: int = 0\n\nclass Q(P): ...\n\np = P(x=1, y=2)\nq = Q(x=3)\ndict(x=1)\nmatch p:\n    case P(x=5): ...\n    case Q(y=1): ...\n",
    );
    let r = rename(&t, "a.py", "x: int", "left");
    let a = r.after("a.py");
    assert!(a.contains("('left', 'y')") && a.contains("    left: int") && a.contains("P(left=1, y=2)") && a.contains("Q(left=3)") && a.contains("dict(x=1)") && a.contains("P(left=5)"), "{a}");
}

#[test]
fn a_constructor_s_parameter() {
    let t = Tmp::new(
        "ctor",
        "== a.py\nclass A:\n    def __init__(self, size, *rest, deep=False, **more):\n        self.size = size\n\n    @classmethod\n    def of(cls):\n        return cls(size=1)\n\nclass B(A):\n    def __init__(self, size):\n        super().__init__(size=size)\n\nclass C(A): ...\n\nA(size=1); B(size=2); C(size=3); A(**{'size': 4}); A(**more)\n== b.py\nfrom functools import partial\nimport a\npartial(a.A, size=2)\n",
    );
    let r = rename(&t, "a.py", "size, *rest", "extent");
    let a = r.after("a.py");
    assert!(a.contains("self.size = extent") && a.contains("cls(extent=1)") && a.contains("super().__init__(extent=size)"), "{a}");
    assert!(a.contains("A(extent=1); B(size=2); C(extent=3); A(**{'extent': 4}); A(**more)"), "{a}");
    assert!(a.contains("def __init__(self, size):"));
    assert_eq!(r.after("b.py").lines().last(), Some("partial(a.A, extent=2)"));
}

#[test]
fn fixtures_by_scope() {
    let t = Tmp::new(
        "fixtures",
        "== conftest.py\nimport pytest\n\n@pytest.fixture\ndef db(): ...\n\n@pytest.fixture\ndef user(db):\n    return db.user\n== test_a.py\nimport pytest\n\n@pytest.mark.usefixtures('db')\ndef test_a(db, user):\n    assert db\n\ndef helper(db): ...\n== sub/conftest.py\nimport pytest\n\n@pytest.fixture\ndef db(db):\n    return db\n== sub/test_b.py\ndef test_b(db):\n    assert db\n== sub/test_c.py\ndef test_c(request):\n    request.getfixturevalue('db')\n",
    );
    let r = rename_with(&t.project(), None, "conftest.py", "db()", "base", false);
    assert_eq!(r.relatives.others, ["sub/conftest.py"]);
    assert!(r.after("conftest.py").contains("def base()") && r.after("conftest.py").contains("def user(base):\n    return base.user"));
    assert!(r.after("test_a.py").contains("usefixtures('base')\ndef test_a(base, user):\n    assert base\n\ndef helper(db)"));
    assert!(r.after("sub/conftest.py").contains("def db(base):\n    return base"));
    assert_eq!((r.after("sub/test_b.py"), r.after("sub/test_c.py")), ("", ""));
    let r = rename(&t, "test_a.py", "db, user", "base");
    assert!(r.after("sub/conftest.py").contains("def base(base)") && r.after("sub/test_b.py").contains("(base)") && r.after("sub/test_c.py").contains("('base')"));
}

#[test]
fn parametrized_names() {
    let t = Tmp::new("parametrize", "== test_a.py\nimport pytest\n\n@pytest.mark.parametrize('left, right', [(1, 'left')])\ndef test_a(left, right):\n    assert left\n");
    let r = rename(&t, "test_a.py", "left, right):", "a");
    assert_eq!(r.after("test_a.py"), "import pytest\n\n@pytest.mark.parametrize('a, right', [(1, 'left')])\ndef test_a(a, right):\n    assert a\n");
}

#[test]
fn unsaved_text_broken_code_and_line_breaks() {
    let t = Tmp::new("open", "== a.py\n== b.py\nfrom a import old\nold()\ndef broken(:\n");
    std::fs::write(t.root.join("a.py"), "\u{feff}def \u{444}(): ...\r\ndef old(): ...\r\n").unwrap();
    let p = t.project_with(vec![(t.root.join("b.py"), "from a import old\nx = '\u{444}\u{1f600}'; old(\u{444}=1)\n\ndef broken(:\n".into())]);
    let r = rename_with(&p, None, "a.py", "old", "new", true);
    assert_eq!(r.after("a.py"), "def \u{444}(): ...\ndef new(): ...\n");
    assert_eq!(r.after("b.py"), "from a import new\nx = '\u{444}\u{1f600}'; new(\u{444}=1)\n\ndef broken(:\n");
}

#[test]
fn names_that_would_mean_something_else() {
    let t = Tmp::new(
        "hidden",
        "== a.py\ndef run(): ...\n\ndef f(go):\n    run()\n\ndef g():\n    total = 1\n    return len([total])\n",
    );
    let r = rename(&t, "a.py", "run", "go");
    assert_eq!(r.conflicts.len(), 1);
    assert!(matches!(r.conflicts[0], Conflict::Hidden { .. }));
    let r = rename(&t, "a.py", "total", "len");
    assert!(matches!(r.conflicts[..], [Conflict::Hidden { .. }]), "{:?}", r.conflicts);
    assert!(rename(&t, "a.py", "total", "sum").conflicts.is_empty());
    assert!(is_name("match") && is_name("\u{444}") && !is_name("class") && !is_name("1a") && !is_name("a b") && !is_name(""));
}

fn change(tmp: &Tmp, file: &str, mark: &str, new: &str) -> Result<(SignatureChange, Vec<String>), String> {
    let p = tmp.project();
    let (f, b) = at(&p, file, mark);
    let finder = Finder { project: &p, types: None };
    let (g, related) = finder.signature_group(FuncId { file: f, at: b }, true).unwrap();
    let new = syntax::signature::parse_signature(new).unwrap();
    Ok((block_on(finder.change_signature(FuncId { file: f, at: b }, &g, &new, false))?, related))
}

fn text_of<'a>(c: &'a SignatureChange, file: &str) -> &'a str {
    c.changes.iter().find(|c| c.path.ends_with(Path::new(file))).map_or("", |c| &c.after)
}

#[test]
fn a_signature_changes_with_overrides_and_calls() {
    let t = Tmp::new("signature", SHAPES);
    let (c, related) = change(&t, "pkg/round.py", "area(self, unit=2)", "self, scale=1, unit as measure=2").unwrap();
    assert_eq!((related, c.functions), (vec!["Shape.area".to_string()], 3));
    assert!(text_of(&c, "pkg/base.py").contains("def area(self, scale=1, measure=1): ..."));
    let round = text_of(&c, "pkg/round.py");
    assert!(round.contains("super().area(measure=measure)") && round.contains("area(self, scale=1, measure=3)") && round.contains("Circle.area(self, measure=measure)"), "{round}");
    assert!(text_of(&c, "main.py").contains("Circle().area(measure=5)"));
    assert_eq!(c.left.iter().map(|l| l.line).collect::<Vec<_>>(), [5]);
}

#[test]
fn documentation_defaults_and_nested_calls() {
    let t = Tmp::new(
        "nested",
        "== a.py\ndef f(a, b=1, *rest, **more):\n    \"\"\"Adds.\n\n    :param a: first\n    :param b: second\n    \"\"\"\n    return a\n\nf(f(1, 2), f(3, b=4))\nf(1, 2, 3, z=5)\nf(\n    1,  # one\n    2,\n)\nmap(f, [1])\nx = [f(*v), f(**w)]\n",
    );
    let (c, _) = change(&t, "a.py", "f(a", "b, a, c=None, *rest, **more").unwrap();
    let a = text_of(&c, "a.py");
    assert!(a.contains("    :param b: second\n") && a.contains(":param c: Defaults to ``None``."), "{a}");
    assert!(a.contains("f(2, 1, None, 3, z=5)") && a.contains("f(\n    2,\n    1,  # one\n)"), "{a}");
    // `b` was left out in none of the inner ones: the outer has them as they are now.
    assert!(a.contains("f(b=4, a=3)") || a.contains("f(4, 3)"), "{a}");
    let why: Vec<(usize, bool)> = c.left.iter().map(|l| (l.line, l.why.is_empty())).collect();
    assert_eq!(why, [(14, false), (15, false), (15, false)], "{:?}", c.left);
    assert!(change(&t, "a.py", "f(a", "a=1, b").is_err());
}

#[test]
fn overrides_keep_what_is_their_own() {
    use syntax::signature::{parse_params, parse_signature};
    let go = |own: &str, old: &str, new: &str| same_text(&signature_of(own, old, new));
    fn signature_of(own: &str, old: &str, new: &str) -> Result<String, String> {
        crate::signature::same_change(&parse_params(own).unwrap(), &parse_params(old).unwrap(), &parse_signature(new).unwrap()).map(|r| r.0)
    }
    fn same_text(r: &Result<String, String>) -> String {
        r.clone().unwrap_or_else(|e| format!("error: {e}"))
    }
    assert_eq!(go("self, x: int, extra=0", "self, x", "self, x, y=1"), "self, x: int, y=1, extra=0");
    assert_eq!(go("self, other, *, k", "self, x", "self, x as z, y=1"), "self, other, y=1, *, k");
    assert_eq!(go("self, *args, **kw", "self, x", "self, x, y=1"), "self, y=1, *args, **kw");
    assert_eq!(go("self, x, own", "self, x", "self, x=1"), "error: 'own' without a default follows one with a default");
    assert_eq!(go("self, a, b", "self, a, b", "self, b, a"), "self, b, a");
}

fn moved(tmp: &Tmp, file: &str, mark: &str, target: &str) -> Result<Move, String> {
    let p = tmp.project();
    let (f, b) = at(&p, file, mark);
    block_on(Finder { project: &p, types: None }.move_definition(f, b, target))
}

fn after<'a>(c: &'a [Change], file: &str) -> &'a str {
    c.iter().find(|c| c.path.ends_with(Path::new(file))).map_or("", |c| &c.after)
}

const TOOLS: &str = "\
== app/__init__.py
from .tools import grow, shrink  # both
== app/tools.py
\"\"\"Tools.\"\"\"
import os
from typing import TYPE_CHECKING
from .units.size import Size
from . import units

if TYPE_CHECKING:
    from app.units.size import Big

LIMIT = 3


def grow(s: Size, big: 'Big' = None) -> Size:
    from .units import size
    b: Big = units
    return Size(os.path.join(s, LIMIT))


def shrink(s):
    return grow(s)
== app/units/__init__.py
== app/units/size.py
class Size: ...
class Big(Size): ...
== app/units/more.py
from ..tools import (
    LIMIT,
    grow,
)
grow(1)
== main.py
import app.tools
from app import tools
from app.tools import grow as g; g(1)
app.tools.grow(2)
tools.grow(3)
patch('app.tools.grow')
def f():
    from app.tools import grow
    grow(4)
";

#[test]
fn a_function_moves_with_what_it_needs() {
    let t = Tmp::new("move", TOOLS);
    let r = moved(&t, "app/tools.py", "grow(s: Size", "app/units/scale.py").unwrap();
    let (path, text) = r.created.clone().unwrap();
    assert!(path.ends_with("scale.py"));
    assert!(text.contains("import os\n") && text.contains("from .size import Size\n") && text.contains("from .. import units\n") && text.contains("from ..tools import LIMIT\n"), "{text}");
    assert!(text.contains("if TYPE_CHECKING:\n    from app.units.size import Big\n") && text.contains("    from . import size\n"), "{text}");
    let tools = after(&r.changes, "app/tools.py");
    assert!(tools.contains("from .units.scale import grow\n") && !tools.contains("def grow") && r.circular, "{tools}");
    assert_eq!(after(&r.changes, "app/__init__.py"), "from .tools import shrink  # both\nfrom .units.scale import grow\n");
    assert_eq!(after(&r.changes, "app/units/more.py"), "from ..tools import (\n    LIMIT,\n)\nfrom .scale import grow\ngrow(1)\n");
    let main = after(&r.changes, "main.py");
    assert!(main.contains("from app.units.scale import grow as g; g(1)") && main.contains("import app.units.scale\n") && main.contains("app.units.scale.grow(2)"), "{main}");
    assert!(main.contains("from app.units import scale\n") && main.contains("\nscale.grow(3)") && main.contains("    from app.units.scale import grow\n    grow(4)"), "{main}");
    assert_eq!(r.left.iter().map(|l| l.line).collect::<Vec<_>>(), [5]);
}

#[test]
fn a_move_into_a_module_that_has_the_name() {
    let t = Tmp::new("move-into", "== a.py\nX = 1\ndef f(): return X\ndef g(): return X\n== b.py\nfrom a import f\nX = 2\nf()\n== c.py\nfrom a import g\n\ng()\n");
    assert!(moved(&t, "a.py", "f()", "b.py").unwrap_err().contains("'X'"));
    let r = moved(&t, "a.py", "g()", "c.py").unwrap();
    assert_eq!(after(&r.changes, "c.py"), "from a import X\n\ng()\n\n\ndef g(): return X\n");
    let t = Tmp::new("move-has", "== a.py\ndef f(): ...\n== b.py\ndef f(): ...\n");
    assert!(moved(&t, "a.py", "f()", "b.py").unwrap_err().contains("already has"));
}

fn relocated(tmp: &Tmp, r: Relocation) -> (Vec<Change>, usize) {
    let p = tmp.project();
    let (e, left) = relocate(&p, &r);
    (crate::changes(&p, &e).unwrap(), left.len())
}

#[test]
fn a_module_moves_with_relative_imports() {
    let t = Tmp::new("relocate", TOOLS);
    let (c, left) = relocated(&t, Relocation { from: "app/tools".into(), to: "app/units/kit".into(), package: None });
    assert!(after(&c, "app/tools.py").contains("from .size import Size\nfrom .. import units\n") && after(&c, "app/tools.py").contains("    from . import size\n"), "{}", after(&c, "app/tools.py"));
    assert!(after(&c, "app/__init__.py").starts_with("from .units.kit import grow, shrink  # both"));
    assert!(after(&c, "app/units/more.py").starts_with("from .kit import ("));
    let main = after(&c, "main.py");
    assert!(main.contains("import app.units.kit\nfrom app.units import kit as tools\n") && main.contains("app.units.kit.grow(2)\ntools.grow(3)"), "{main}");
    assert_eq!(left, 1);
    // Renamed in its place: the name in the code changes too.
    let (c, _) = relocated(&t, Relocation { from: "app/tools".into(), to: "app/kit".into(), package: None });
    assert!(after(&c, "main.py").contains("from app import kit\n") && after(&c, "main.py").contains("\nkit.grow(3)"), "{}", after(&c, "main.py"));
    assert_eq!(after(&c, "app/tools.py"), "");
    // A folder with everything in it.
    let (c, _) = relocated(&t, Relocation { from: "app/units".into(), to: "lib".into(), package: None });
    assert!(after(&c, "app/tools.py").contains("from lib.size import Size\nimport lib as units\n"), "{}", after(&c, "app/tools.py"));
    assert!(after(&c, "app/units/more.py").contains("from app.tools import ("));
}

#[test]
fn a_module_becomes_a_package_and_back() {
    let t = Tmp::new("package", TOOLS);
    let to = Relocation { from: "app/tools".into(), to: "app/tools".into(), package: Some(("app/tools.py".into(), "app/tools/__init__.py".into())) };
    let (c, _) = relocated(&t, to);
    assert_eq!(c.len(), 1);
    let text = after(&c, "app/tools.py");
    assert!(text.contains("from ..units.size import Size\nfrom .. import units\n") && text.contains("    from ..units import size\n"), "{text}");
    let t = Tmp::new("module", "== app/tools/__init__.py\nfrom ..units import a\nfrom .. import b\n== app/units.py\na = 1\n== app/b.py\n");
    let back = Relocation { from: "app/tools".into(), to: "app/tools".into(), package: Some(("app/tools/__init__.py".into(), "app/tools.py".into())) };
    assert_eq!(after(&relocated(&t, back).0, "app/tools/__init__.py"), "from .units import a\nfrom . import b\n");
}

/// A type checker for tests: what the mark in a file leads to.
#[derive(Default)]
struct Fake {
    definitions: Vec<((PathBuf, lint::Pos), Vec<lsp::Location>)>,
    ancestry: Vec<lsp::HierItem>,
}

impl Fake {
    fn leads(mut self, p: &Project, from: (&str, &str), to: &[(&str, &str)]) -> Fake {
        let pos = |(file, mark): (&str, &str)| {
            let (f, b) = at(p, file, mark);
            (p.path(f), p.module(f).unwrap().pos(b))
        };
        let to = to.iter().map(|t| pos(*t)).map(|(path, start)| lsp::Location { path, start, end: lint::Pos { line: start.line, col: start.col + 1 } }).collect();
        self.definitions.push((pos(from), to));
        self
    }
}

impl Types for Fake {
    fn definition(&self, path: &Path, at: lint::Pos) -> futures::future::BoxFuture<'static, Option<Vec<lsp::Location>>> {
        let found = self.definitions.iter().find(|d| d.0 .0 == path && d.0 .1 == at).map(|d| d.1.clone());
        Box::pin(async move { found })
    }

    fn references(&self, _: &Path, _: lint::Pos) -> futures::future::BoxFuture<'static, Option<Vec<lsp::Location>>> {
        Box::pin(async { None })
    }

    fn ancestry(&self, _: &Path, _: lint::Pos) -> futures::future::BoxFuture<'static, Option<Vec<lsp::HierItem>>> {
        let found = self.ancestry.clone();
        Box::pin(async move { Some(found) })
    }
}

#[test]
fn types_decide_about_attributes() {
    let t = Tmp::new("types", "== a.py\nclass A:\n    def go(self): ...\nclass B:\n    def go(self): ...\n== b.py\ndef f(p, q, r, s):\n    p.go()\n    q.go()\n    r.go()\n    s.go()\n");
    let p = t.project();
    let a = ("a.py", "go(self)");
    let types = Fake::default().leads(&p, ("b.py", "go()\n    q"), &[a]).leads(&p, ("b.py", "go()\n    r"), &[("a.py", "B:")]).leads(&p, ("b.py", "go()\n    s"), &[a, ("a.py", "B:")]);
    let r = rename_with(&p, Some(&types), "a.py", "go(self)", "run", true);
    assert_eq!(r.after("b.py"), "def f(p, q, r, s):\n    p.run()\n    q.go()\n    r.go()\n    s.go()\n");
    assert_eq!(r.maybe, [("b.py:4".to_string(), Why::OtherTypes), ("b.py:5".to_string(), Why::NoType)]);
}

#[test]
fn bases_under_other_names() {
    let t = Tmp::new("aliases", "== a.py\nclass C:\n    def go(self): ...\n== b.py\nfrom a import C as Root\nTop = Root\n== c.py\nimport b\nK = b.Top\nclass D(K):\n    def go(self): ...\n== d.py\nclass C: ...\nE = C\nclass F(E):\n    def go(self): ...\n");
    let r = rename(&t, "a.py", "go(self)", "run");
    assert!(r.after("c.py").contains("def run(self)"), "{}", r.after("c.py"));
    assert_eq!(r.after("d.py"), "");
}

#[test]
fn a_method_of_a_library_is_named() {
    let t = Tmp::new("library", "== a.py\nfrom lib import Base\nclass A(Base):\n    def run(self): ...\n    def mine(self): ...\n");
    let lib = std::env::temp_dir().join(format!("litebrisk-refactor-lib-{}.py", std::process::id()));
    std::fs::write(&lib, "import x\nclass Base:\n    def run(self): ...\n").unwrap();
    let base = lsp::HierItem { name: "Base".into(), detail: "lib".into(), kind: 5, path: lib.clone(), at: lint::Pos { line: 1, col: 6 }, raw: Default::default() };
    let types = Fake { ancestry: vec![base], ..Default::default() };
    let p = t.project();
    assert_eq!(rename_with(&p, Some(&types), "a.py", "run(self)", "go", true).relatives.libraries, ["Base"]);
    assert!(rename_with(&p, Some(&types), "a.py", "mine(self)", "go", true).relatives.libraries.is_empty());
    // Without a type checker nothing is known about the base, and that is said.
    assert_eq!(rename_with(&p, None, "a.py", "run(self)", "go", true).relatives.unknown, ["Base"]);
    let _ = std::fs::remove_file(lib);
}

#[test]
fn a_library_looks_names_up() {
    let t = Tmp::new(
        "lookups",
        "== m.py\nfrom django.db import models\nclass P(models.Model):\n    name = models.CharField(name='name')\n    class Meta:\n        ordering = ['-name']\n== q.py\nfrom m import P\nfrom django.db.models import Q\nP.objects.all().filter(name__in=[1]).order_by('-name')\ndef own(name): ...\nown(name=1)\ndef f(qs, b):\n    qs.filter(boss__name=1, surname=2)\n    Q(name=1)\n    b.get_name_display()\n    return '__name__', 'the name'\nP.objects.get(pk=1).friends.filter(name=1)\n== s.py\nfrom rest_framework import serializers\nfrom m import P\nclass S(serializers.ModelSerializer):\n    name = 1\n    class Meta:\n        model = P\n        fields = ['name']\nclass T(serializers.ModelSerializer):\n    class Meta:\n        model = P\n        fields = ['name']\n== migrations/one.py\nX = ('name', 1)\n== t/a.html\nname {{ p.name }} {% if p.name_id %} x.name {{ p.names }}\n== plain.py\nclass C:\n    name = 1\nf(name='name')\n",
    );
    let r = rename(&t, "m.py", "name = models", "title");
    let q = r.after("q.py");
    assert!(q.contains("filter(title__in=[1]).order_by('-title')") && q.contains("own(name=1)") && q.contains("friends.filter(name=1)"), "{q}");
    assert!(r.after("m.py").contains("ordering = ['-title']"));
    assert_eq!(r.after("s.py").matches("title").count(), 1);
    let of = |f: &str| r.maybe.iter().filter(|m| m.0.starts_with(f) && m.1 == Why::Lookup).map(|m| m.0.clone()).collect::<Vec<_>>();
    assert_eq!(of("q.py"), ["q.py:7", "q.py:8", "q.py:9", "q.py:11"]);
    assert_eq!(of("s.py"), ["s.py:4", "s.py:7"]);
    assert_eq!((of("t/a.html").len(), of("migrations").len()), (2, 0));
    // A class without a library behind it has none of this.
    assert!(rename(&t, "plain.py", "name = 1", "title").maybe.iter().all(|m| m.1 != Why::Lookup));
}

#[test]
fn a_signature_a_library_calls() {
    let t = Tmp::new("library-signature", "== a.py\nfrom lib import Base\nclass A(Base):\n    def run(self, a): ...\n    def __init__(self, a): ...\n");
    let warned = |mark: &str, new: &str| change(&t, "a.py", mark, new).unwrap().0.left.iter().any(|l| l.why.contains("base 'Base'"));
    assert!(warned("run(self", "self, b, a"));
    assert!(!warned("run(self", "self, a, b=1"));
    assert!(!warned("__init__(self", "self, b, a"));
}

#[test]
fn a_variable_made_from_itself_many_times() {
    let mut walk = String::from("def f(a, b):\n");
    for _ in 0..40 {
        walk.push_str("    a = b.up\n    b = a.up\n    a = a\n");
    }
    let t = Tmp::new("walk", &format!("== a.py\nclass C:\n    def up(self): ...\n{walk}def g(x):\n    k = C\n    if x: k = C\n    d = k\n    d.up(1)\n"));
    let r = rename(&t, "a.py", "up(self)", "over");
    assert_eq!(r.maybe.len(), 80);
    assert!(r.after("a.py").contains("d.over(1)"));
}

#[test]
fn unusual_code() {
    let t = Tmp::new(
        "unusual",
        "== a.py\nfrom typing import overload\nclass Outer:\n    class Inner:\n        @overload\n        async def get(self, k: int) -> int: ...\n        @overload\n        async def get(self, k: str) -> str: ...\n        async def get(self, k): return k\n        async def both(self):\n            return f\"{await self.get(1)!r:>{self.get}} get\"\n    async def use(self):\n        async with Outer.Inner().get(1) as x, Outer.Inner().get(k=2):\n            return [y async for y in Outer.Inner().get(3)]\nget = lambda get: get\n",
    );
    let r = rename(&t, "a.py", "get(self, k: int)", "fetch");
    let a = r.after("a.py");
    assert_eq!(a.matches("async def fetch(").count(), 3);
    assert!(a.contains("f\"{await self.fetch(1)!r:>{self.fetch}} get\"") && a.ends_with("get = lambda get: get\n"), "{a}");
    assert!(a.contains("Outer.Inner().fetch(1) as x, Outer.Inner().fetch(k=2)") && a.contains("Outer.Inner().fetch(3)"), "{a}");
    let (c, _) = change(&t, "a.py", "get(self, k):", "self, k as key, first=0").unwrap();
    let a = text_of(&c, "a.py");
    assert!(a.contains("get(self, key: int, first=0) -> int") && a.contains("get(self, key: str, first=0) -> str") && a.contains("get(self, key, first=0): return key"), "{a}");
    assert!(a.contains("key=2"), "{a}");
    // A new parameter without a default: the calls have nothing to pass.
    let (c, _) = change(&t, "a.py", "get(self, k):", "self, k, more").unwrap();
    assert_eq!((c.calls, c.left.iter().filter(|l| l.why.contains("'more'")).count()), (0, 4), "{:?}", c.left);
}
