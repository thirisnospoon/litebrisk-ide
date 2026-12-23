use super::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Modules by their dotted name.
#[derive(Default)]
struct Texts(HashMap<String, (PathBuf, Arc<ModuleFacts>)>);

impl Modules for Texts {
    fn load(&self, _: &FilePath, module: &str) -> Option<(PathBuf, Arc<ModuleFacts>)> {
        self.0.get(module.trim_start_matches('.')).cloned()
    }
}

fn parse(text: &str) -> Tree {
    crate::parse_full(crate::Lang::Python, text, None).unwrap()
}

fn run(file: &str, text: &str, modules: &[(&str, &str)]) -> Vec<Finding> {
    let of = |(name, text): &(&str, &str)| (name.to_string(), (PathBuf::from(format!("{name}.py")), Arc::new(ModuleFacts::of(&parse(text), text))));
    let modules = Texts(modules.iter().map(of).collect());
    check(&parse(text), text, &Context { file: FilePath::new(file), tests: file.contains("test"), modules: &modules, fixtures: &["outer".to_string()] })
}

/// The findings as `code: the text they are at`.
fn found(file: &str, text: &str) -> Vec<String> {
    run(file, text, &[]).iter().map(|f| format!("{}: {}", f.problem.code(), &text[f.range.clone()])).collect()
}

fn silent(file: &str, text: &str) {
    assert!(!parse(text).root_node().has_error(), "the sample does not parse:\n{text}");
    assert_eq!(found(file, text), [""; 0], "\n{text}");
}

/// The text after the fix of the only finding.
fn fixed(file: &str, text: &str) -> String {
    let all = run(file, text, &[]);
    assert_eq!(all.len(), 1, "{all:?}");
    let (_, edits) = all[0].fix.clone().expect("a fix");
    apply(text, edits)
}

fn apply(text: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|e| std::cmp::Reverse((e.0.start, e.0.end)));
    let mut out = text.to_string();
    for (r, new) in edits {
        out.replace_range(r, &new);
    }
    out
}

#[test]
fn methods_without_parameters() {
    let t = "class A:\n    def go():\n        pass\n\n    @classmethod\n    def make():\n        pass\n\n    def stop(self): ...\n";
    assert_eq!(found("a.py", t), ["no-self-parameter: go", "no-self-parameter: make"]);
    let all = run("a.py", t, &[]).into_iter().flat_map(|f| f.fix.unwrap().1).collect();
    assert_eq!(apply(t, all), t.replace("go()", "go(self)").replace("make()", "make(cls)"));
    for ok in [
        "class A:\n    @staticmethod\n    def go(): ...\n",
        "class A:\n    @validator\n    def go(): ...\n",
        "class A:\n    def go(*args): ...\n    def run(**kw): ...\n",
        // Only a group of functions, and methods found by their names.
        "class A:\n    def go(): ...\n    def run(): ...\n",
        "class A:\n    def get(self, n):\n        return getattr(A, n)()\n    def go(): ...\n",
        // Helpers of the class body.
        "class A:\n    def make():\n        return 1\n    x = make()\n",
        "class A:\n    def make():\n        return 1\n    make = staticmethod(make)\n",
        "class IThing(Interface):\n    def go(): ...\n",
        "def outer():\n    def go(): ...\n",
        "class A:\n    def a(self):\n        def go(): ...\n        return go\n",
    ] {
        silent("a.py", ok);
    }
    // Half-typed code, and stubs.
    assert!(run("a.py", "class A:\n    def go():\n        x = (\n", &[]).is_empty());
    silent("a.pyi", "class A:\n    def go(): ...\n");
}

#[test]
fn results_that_are_none() {
    let t = "def f(names: list[str]):\n    out = []\n    a = out.sort()\n    b = [1].append(2)\n    for x in names.reverse():\n        pass\n    return out.sort(key=len)\n";
    assert_eq!(found("a.py", t), ["none-result: out.sort()", "none-result: [1].append(2)", "none-result: names.reverse()", "none-result: out.sort(key=len)"]);
    assert_eq!(found("a.py", "d = dict(a)\nprint(len(d.update(b)))\nimport random\ny = random.shuffle(z)\n"), ["none-result: d.update(b)", "none-result: random.shuffle(z)"]);
    assert_eq!(fixed("a.py", "def f():\n    x = [3]\n    y = x.sort()\n"), "def f():\n    x = [3]\n    x.sort()\n    y = x\n");
    assert_eq!(fixed("a.py", "x = [3]\nx = (x.sort())\n"), "x = [3]\nx.sort()\nx = (x)\n");
    assert_eq!(fixed("a.py", "x = [3]\nx = x.sort(key=len)  # why\n"), "x = [3]\nx.sort(key=len)  # why\n");
    for ok in [
        "x = []\nx.sort()\n",
        // Other classes return something.
        "def f(df, q):\n    a = df.append(1)\n    b = q.update(x=1)\n    return a, b\n",
        "x = pd.Series()\ny = x.append(z)\n",
        "x = [1]\nif c:\n    x = Frame()\ny = x.append(2)\n",
        "for x in rows:\n    y = x.append(1)\n",
        "x = []\nwith a as x:\n    y = x.append(1)\n",
        "x = [1]\ny = x.pop()\nz = x.copy()\n",
        "_ = [1].append(2)\nseen = set()\na = [x for x in y if not (x in seen or seen.add(x))]\n",
        "def f():\n    log = []\n    return log.append(1)\n",
        "def f(x=[]):\n    return x.sort()\n",
        "def f():\n    x = []\n    def g():\n        nonlocal x\n        x = Frame()\n    g()\n    y = x.append(1)\n",
        "def f(x: list | Frame):\n    return x.sort()\n",
        "cb = lambda x: x.append(1)\n",
    ] {
        silent("a.py", ok);
    }
}

const BASE: &str = "class Base:\n    def __init__(self, a, b=1):\n        self.a = a\n\n    def show(self):\n        return self.a\n\n";

#[test]
fn init_of_the_base() {
    let t = format!("{BASE}class C(Base):\n    def __init__(self, a, c):\n        self.c = c\n");
    assert_eq!(found("a.py", &t), ["missing-super-init: __init__"]);
    assert_eq!(fixed("a.py", &t), t.replace("        self.c = c", "        super().__init__(a)\n        self.c = c"));
    let doc = t.replace("        self.c = c", "        \"\"\"Doc.\"\"\"");
    assert_eq!(fixed("a.py", &doc), doc.replace("Doc.\"\"\"", "Doc.\"\"\"\n        super().__init__(a)"));
    // Nothing to pass for `a`: no fix, but still a finding.
    let other = t.replace("(self, a, c)", "(self, c)");
    assert!(run("a.py", &other, &[]).iter().all(|f| f.fix.is_none()) && found("a.py", &other).len() == 1);
    let class = |body: &str| format!("{BASE}class C(Base):\n    def __init__(self, c):\n{body}");
    for ok in [
        class("        super().__init__(c)\n"),
        class("        super(C, self).__init__(c)\n"),
        class("        Base.__init__(self, c)\n"),
        // Everything the base sets is set here too.
        class("        self.a = c\n"),
        class("        self._start()\n    def _start(self):\n        super().__init__(1)\n"),
        class("        self.__dict__.update(c)\n"),
        class("        raise NotImplementedError\n"),
        format!("{BASE}class FakeBase(Base):\n    def __init__(self): ...\n"),
        format!("{BASE}class C(Base): ...\n"),
        format!("{BASE}@decorated\nclass C(Base):\n    def __init__(self): ...\n"),
        // What reads the attribute is replaced.
        class("        self.c = c\n    def show(self):\n        return self.c\n"),
        // A property in place of the attribute.
        class("        self.x = c\n    @property\n    def a(self): ...\n"),
        "class Base:\n    def __init__(self): ...\nclass C(Base):\n    def __init__(self): ...\n".into(),
        "from x import Base\nclass C(Base):\n    def __init__(self): ...\n".into(),
        "class C(Exception):\n    def __init__(self): ...\n".into(),
        "class C(dict):\n    def __init__(self): ...\n".into(),
        "@dataclass\nclass Base:\n    a: int\nclass C(Base):\n    def __init__(self): ...\n".into(),
        format!("{BASE}Base = other\nclass C(Base):\n    def __init__(self): ...\n"),
        format!("{BASE}class C(make(Base)):\n    def __init__(self): ...\n"),
        // One of the bases is unknown: its `__init__` may be the next one.
        format!("{BASE}class C(Mixin, Base):\n    def __init__(self): ...\n"),
    ] {
        silent("a.py", &ok);
    }
    silent("test_a.py", &t);
}

#[test]
fn attributes_after_init() {
    let class = |rest: &str| format!("class C:\n    def __init__(self):\n        self.a = 1\n{rest}");
    let t = class("\n    def open(self):\n        self.b, self.a = f()\n\n    def read(self):\n        return self.b\n");
    assert_eq!(found("a.py", &t), ["attribute-outside-init: b"]);
    assert_eq!(fixed("a.py", &t), t.replacen("self.a = 1\n", "self.a = 1\n        self.b = None\n", 1));
    let comment = t.replacen("self.a = 1", "self.a = 1  # one", 1);
    assert_eq!(fixed("a.py", &comment), comment.replacen("# one\n", "# one\n        self.b = None\n", 1));
    let read = "    def read(self):\n        return self.b\n";
    for ok in [
        // Set by a property's setter that `__init__` uses.
        format!("class C:\n    def __init__(self, v):\n        self.v = v\n    @property\n    def v(self): ...\n    @v.setter\n    def v(self, x):\n        self.b = x\n{read}"),
        // Called by the base class.
        format!("class A:\n    def __init__(self):\n        self.build()\nclass C(A):\n    def __init__(self):\n        super().__init__()\n    def build(self):\n        self.b = 1\n{read}"),
        // Only used where it is set.
        class("    def open(self):\n        self.b = 1\n        return self.b\n"),
        class(&format!("    b = None\n    def open(self):\n        self.b = 1\n{read}")),
        class(&format!("    b: int\n    def open(self):\n        self.b = 1\n{read}")),
        // `__init__` calls what sets it, also through another method or as a callback.
        format!("class C:\n    def __init__(self):\n        self.reset()\n    def reset(self):\n        self.again()\n    def again(self):\n        self.b = 1\n{read}"),
        class(&format!("    def setUp(self):\n        self.b = 1\n{read}")),
        class(&format!("    def __enter__(self):\n        self.b = 1\n{read}")),
        class(&format!("    def open(self):\n        self.b = 1\n{read}        if hasattr(self, 'b'): ...\n")),
        class("    def open(self):\n        self.b = 1\n    def read(self):\n        try:\n            return self.b\n        except AttributeError: ...\n"),
        class("    @property\n    def b(self): ...\n    @b.setter\n    def b(self, v): ...\n    def open(self):\n        self.b = 1\n    def read(self):\n        return self.b\n"),
        class("    def fit(self):\n        self.coef_ = 1\n    def read(self):\n        return self.coef_\n"),
        // No `__init__`: a Django or pydantic model, or a test.
        format!("class C:\n    def open(self):\n        self.b = 1\n{read}"),
        format!("class C(Unknown):\n    def __init__(self): ...\n    def open(self):\n        self.b = 1\n{read}"),
        class(&format!("    def __getattr__(self, n): ...\n    def open(self):\n        self.b = 1\n{read}")),
        class(&format!("    def open(self):\n        setattr(self, n, 1)\n        self.b = 1\n{read}")),
        class("    @classmethod\n    def make(cls):\n        cls.b = 1\n    def read(self):\n        return self.b\n"),
    ] {
        silent("a.py", &ok);
    }
    // The base class has it.
    let sub = format!("from base import Base\nclass C(Base):\n    def __init__(self): ...\n    def open(self):\n        self.b = 1\n{read}");
    assert!(run("a.py", &sub, &[("base", "class Base:\n    b = 1\n")]).is_empty());
    assert_eq!(run("a.py", &sub, &[("base", "class Base: ...\n")]).len(), 1);
}

#[test]
fn open_abstract_methods() {
    let base = "from abc import ABC, abstractmethod\nclass Shape(ABC):\n    @abstractmethod\n    def area(self): ...\n    @property\n    @abstractmethod\n    def name(self): ...\n\n";
    let t = format!("{base}class Dot(Shape):\n    def area(self): ...\n");
    assert_eq!(run("a.py", &t, &[]).iter().map(|f| f.problem.clone()).collect::<Vec<_>>(), [Problem::Abstract(vec!["name".into()])]);
    assert_eq!(run("a.py", &format!("{base}class Dot(Shape): ...\nd = Dot()\n"), &[]).len(), 1);
    for ok in [
        format!("{base}class Dot(Shape):\n    name = 'dot'\n    def area(self): ...\n"),
        format!("{base}class AbstractDot(Shape):\n    def area(self): ...\n"),
        // Writes none of them: another abstract class.
        format!("{base}class Dot(Shape):\n    def more(self): ...\n"),
        format!("{base}class DotBase(Shape): ...\nDotBase()\n"),
        format!("{base}class Dot(Shape, ABC): ...\nDot()\n"),
        format!("{base}class Dot(Shape):\n    @abstractmethod\n    def more(self): ...\n"),
        format!("{base}class Dot(Shape): ...\nclass Small(Dot):\n    name = ''\n    def area(self): ...\n"),
        format!("{base}@total\nclass Dot(Shape): ...\nDot()\n"),
        format!("{base}class Named:\n    name = ''\nclass Dot(Named, Shape):\n    def area(self): ...\n"),
        format!("{base}class Dot(Shape, Unknown): ...\nDot()\n"),
        // Without the metaclass nothing is enforced.
        "from abc import abstractmethod\nclass A:\n    @abstractmethod\n    def a(self): ...\nclass B(A): ...\n".into(),
    ] {
        silent("a.py", &ok);
    }
    // Protocols and generics of `typing` say nothing.
    silent("a.py", "from typing import Protocol, Generic, TypeVar\nT = TypeVar('T')\nclass P(Protocol):\n    def a(self): ...\nclass B(P, Generic[T]): ...\n");
}

#[test]
fn excepts_out_of_order() {
    let t = "try:\n    a()\nexcept Exception:\n    b()\nexcept (KeyError, ValueError) as e:\n    c()\nfinally:\n    d()\n";
    assert_eq!(found("a.py", t), ["except-order: KeyError, ValueError"]);
    assert_eq!(fixed("a.py", t), "try:\n    a()\nexcept (KeyError, ValueError) as e:\n    c()\nexcept Exception:\n    b()\nfinally:\n    d()\n");
    assert_eq!(found("a.py", "try:\n    a()\nexcept IOError:\n    b()\nexcept FileNotFoundError:\n    c()\n"), ["except-order: FileNotFoundError"]);
    for ok in [
        "try:\n    a()\nexcept KeyError:\n    b()\nexcept Exception:\n    c()\nexcept BaseException:\n    d()\nexcept:\n    e()\n",
        // One of the two may still come.
        "try:\n    a()\nexcept LookupError:\n    b()\nexcept (KeyError, ValueError):\n    c()\n",
        "from redis import TimeoutError\ntry:\n    a()\nexcept OSError:\n    b()\nexcept TimeoutError:\n    c()\n",
        "try:\n    a()\nexcept OSError:\n    b()\nexcept socket.timeout:\n    c()\n",
        "try:\n    a()\nexcept* OSError:\n    b()\nexcept* TimeoutError:\n    c()\n",
        "try:\n    a()\nexcept errors:\n    b()\nexcept KeyError:\n    c()\n",
    ] {
        silent("a.py", ok);
    }
}

#[test]
fn unhashable_items() {
    assert_eq!(found("a.py", "d = {[1, 2]: 'a', (1, [2]): 'b'}\ns = {1, {'a': 1}}\n"), ["unhashable-item: [1, 2]", "unhashable-item: (1, [2])", "unhashable-item: {'a': 1}"]);
    assert_eq!(fixed("a.py", "d = {[1]: 'a'}\n"), "d = {(1,): 'a'}\n");
    assert_eq!(fixed("a.py", "d = {1, [x, y]}\n"), "d = {1, (x, y)}\n");
    assert_eq!(fixed("a.py", "d = {1, {x for x in y}}\n"), "d = {1, frozenset({x for x in y})}\n");
    assert_eq!(fixed("a.py", "d = {1, [x for x in y]}\n"), "d = {1, tuple(x for x in y)}\n");
    for ok in [
        "d = {'a': [1], (1, 2): {}, f([1]): 1, **{}}\ns = {*[1, 2], tuple([1])}\n",
        "name = {{ cookiecutter.name }}\n",
        "with pytest.raises(TypeError):\n    x = {[]: 1}\n",
        "try:\n    x = {[]: 1}\nexcept TypeError: ...\n",
        "match x:\n    case {'a': [1]}: ...\n",
        "x: dict[str, list] = {}\ny[[1, 2]] = 1\n",
    ] {
        silent("a.py", ok);
    }
}

#[test]
fn loops_with_one_variable() {
    assert_eq!(found("a.py", "for i in a:\n    for i in b:\n        f(i)\n    g(i)\n"), ["loop-variable-reused: i"]);
    for ok in [
        "for i in a:\n    for i in b:\n        f(i)\n",
        "for i in a:\n    g(i)\n    for i in b:\n        f(i)\n",
        "for i in a:\n    for i in b:\n        if i: break\n    g(i)\n",
        "for i in a:\n    for i in b: ...\n    i = 1\n    g(i)\n",
        "for i in a:\n    for i in b: ...\n    for i in c:\n        g(i)\n",
        "for _ in a:\n    for _ in b: ...\n    g(_)\n",
        "for i in a:\n    if x:\n        for i in b: ...\n    else:\n        g(i)\n",
        "for i in a:\n    x = [i for i in b]\n    g(i)\n",
        "for i in a:\n    def f():\n        for i in b: ...\n    g(i)\n",
        "for i in a:\n    for i in b: ...\n    x.i = f(i=1)\n",
    ] {
        silent("a.py", ok);
    }
}

#[test]
fn flags_as_positions() {
    let head = "import re\nWORD = re.compile('a')\n";
    let t = format!("{head}WORD.search(s, re.I)\nWORD.sub('', s, re.M | re.S)\nre.compile('a').match(s, re.IGNORECASE)\n");
    assert_eq!(found("a.py", &t), ["misplaced-regex-flag: re.I", "misplaced-regex-flag: re.M | re.S", "misplaced-regex-flag: re.IGNORECASE"]);
    for ok in ["re.search('a', s, re.I)\n", "WORD.search(s, 2)\nWORD.sub(re.I, s)\n", "other.search('a', re.I)\n", "s.str.match('a', re.I)\n", "WORD.search(s, re.escape)\n"] {
        silent("a.py", &format!("{head}{ok}"));
    }
}

const FIXTURE: &str = "import pytest\n\n@pytest.fixture\ndef client():\n    return 1\n\n";

#[test]
fn fixtures_not_asked_for() {
    let t = format!("{FIXTURE}def test_a():\n    r = client.get('/')\n    assert client\n");
    assert_eq!(found("test_a.py", &t), ["fixture-not-requested: client"]);
    assert_eq!(fixed("test_a.py", &t), t.replace("test_a()", "test_a(client)"));
    for ok in [
        "def test_a(client):\n    client.get('/')\n",
        "def test_a():\n    client = make()\n    client.get('/')\n",
        "def test_a():\n    with make() as client:\n        client.get('/')\n",
        "def test_a():\n    from x import client\n    client.get('/')\n",
        "def test_a():\n    for client in x: ...\n    client.get('/')\n",
        "def test_a():\n    client.__wrapped__()\n",
        "def test_a(request):\n    x.client.get(client=1)\n    request.getfixturevalue('client')\n",
        "def helper():\n    client.get('/')\n",
        "def test_a():\n    def inner(client):\n        return client.get('/')\n",
    ] {
        silent("test_a.py", &format!("{FIXTURE}{ok}"));
    }
    // Another name than the function's, and a fixture of a class.
    silent("test_a.py", "import pytest\n@pytest.fixture(name='c')\ndef client(): ...\nclass TestA:\n    @pytest.fixture\n    def shop(self): ...\n    def test_a(self):\n        client()\n        shop()\n");
    silent("a.py", &t);
}

#[test]
fn parametrize_that_does_not_fit() {
    let t = "@pytest.mark.parametrize('a, b', [(1, 2), (3,), pytest.param(1, 2, 3, id='x')])\ndef test_a(a): ...\n";
    assert_eq!(
        found("test_a.py", t),
        ["parametrize-names: 'a, b'", "parametrize-names: (3,)", "parametrize-names: pytest.param(1, 2, 3, id='x')"]
    );
    assert_eq!(fixed("test_a.py", "@pytest.mark.parametrize(('a', 'b'), rows)\ndef test_a(self, a): ...\n"), "@pytest.mark.parametrize(('a', 'b'), rows)\ndef test_a(self, a, b): ...\n");
    for ok in [
        "@pytest.mark.parametrize('a, b', [(1, 2), [3, 4], pytest.param(1, 2, marks=x), (*c,), other])\ndef test_a(a, b): ...\n",
        "@pytest.mark.parametrize('a', [(1, 2), (3,)])\ndef test_a(a): ...\n",
        "@pytest.mark.parametrize(['a'], [(1,)])\ndef test_a(a): ...\n",
        "@pytest.mark.parametrize(NAMES, [(1,)])\ndef test_a(): ...\n",
        "@pytest.mark.parametrize('outer', [1])\ndef test_a(): ...\n",
        "@pytest.fixture\ndef shop(b): ...\n@pytest.mark.parametrize('b', [1])\ndef test_a(shop): ...\n",
        "@pytest.mark.parametrize('b', [1], indirect=True)\ndef test_a(): ...\n",
        "@pytest.mark.parametrize('b', [1])\ndef test_a(**kw): ...\n",
        "@given\n@pytest.mark.parametrize('b', [1])\ndef test_a(): ...\n",
        "@pytest.mark.parametrize('b', [1])\nclass TestA:\n    def test_a(self, b): ...\n",
        "@pytest.mark.parametrize('a, b', [(1, 2) for x in y])\ndef test_a(a, b): ...\n",
    ] {
        silent("test_a.py", ok);
    }
}

#[test]
fn patches_without_parameters() {
    let t = "@patch.object(Shop, 'pay')\n@patch('app.Mail')\ndef test_a(self): ...\n";
    let class = format!("class TestA:\n{}", t.lines().map(|l| format!("    {l}\n")).collect::<String>());
    assert_eq!(found("test_a.py", &class), ["mock-patch-arguments: test_a"]);
    assert_eq!(fixed("test_a.py", &class), class.replace("(self)", "(self, mock_mail, mock_pay)"));
    for ok in [
        "@patch('a.b')\ndef test_a(mock_b): ...\n",
        "@patch('a.b', new=1)\n@patch('a.c', 2)\n@patch.dict(os.environ)\n@patch.object(a, 'b', 3)\ndef test_a(): ...\n",
        "@patch('a.b')\ndef test_a(*args): ...\n",
        "@patch('a.b')\n@other\ndef test_a(): ...\n",
        "@patch.multiple('a', b=DEFAULT)\ndef test_a(): ...\n",
        "@patch('a.b', **kw)\ndef test_a(): ...\n",
        "@repo.patch('/x')\ndef go(): ...\n",
        "@app.patch('/x')\ndef go(): ...\n",
    ] {
        silent("test_a.py", ok);
    }
}

#[test]
fn comments_silence() {
    silent("a.py", "class A:\n    def go():  # litebrisk: ignore[no-self-parameter]\n        pass\n");
    silent("a.py", "d = {\n    [1,\n     2]: 1,  # noqa\n}\n");
    let t = "x = {[1]: \"\"\"\na\n\"\"\"}\ny = {[1]: \\\n  2}\n";
    let rows: Vec<_> = run("a.py", t, &[]).iter().map(|f| f.row).collect();
    // Behind the end of the string and of the continued line.
    assert_eq!(rows, [2, 4]);
}

#[test]
fn odd_texts() {
    for t in ["", "\n", "\u{feff}", "class", "class A(", "try:\nexcept", "for i in", "@", "{[", "x = '", "\t\tdef f(:\n", "класс = {[1]: '😀'"] {
        run("a.py", t, &[]);
        run("test_a.py", t, &[]);
    }
    // Windows line ends, tabs, letters of more than a byte.
    assert_eq!(fixed("a.py", "s = 'жук 😀'\r\nd = {[ 'я' ]: 1}\r\n"), "s = 'жук 😀'\r\nd = {('я',): 1}\r\n");
    let t = "class C:\r\n\tdef __init__(self):\r\n\t\tself.a = 1\r\n\tdef open(self):\r\n\t\tself.b = 1\r\n\tdef read(self):\r\n\t\treturn self.b\r\n";
    assert_eq!(fixed("a.py", t), t.replacen("self.a = 1", "self.a = 1\n\t\tself.b = None", 1));
    // A class that is its own base, directly and around a corner.
    silent("a.py", "class A(A):\n    def __init__(self): ...\nclass B(C):\n    def __init__(self): ...\nclass C(B):\n    def __init__(self): ...\n");
}
