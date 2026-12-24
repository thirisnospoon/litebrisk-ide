# A test of as_code.py, whose names are in W.
import collections
import dataclasses
import datetime as d
import decimal
import enum
import fractions
import pathlib
import re
import typing
import uuid


class Color(enum.Enum):
    RED = "red"


class Mode(enum.Flag):
    A = 1
    B = 2


@dataclasses.dataclass
class Point:
    x: int
    y: typing.Any = None
    made: int = dataclasses.field(default=3, init=False)


# In a file of its own: the __init__ that dataclass writes is told by its having none.
exec(compile("""
@dataclasses.dataclass
class Odd:
    x: int

    def __init__(self):
        self.x = 1
""", "odd.py", "exec"))


class Model:  # as Pydantic's: what the writer looks at
    __pydantic_core_schema__ = {}
    model_config = {}

    class Field:
        def __init__(self, alias=None, default=None):
            self.alias, self.validation_alias, self.default = alias, alias, default

    model_fields = {"a": Field(), "b": Field("beta"), "c": Field(default=1)}

    def __init__(self, a, beta, c=1):
        self.__dict__.update(a=a, b=beta, c=c)
        self.__dict__["_set"] = {"a", "b"}

    __pydantic_fields_set__ = property(lambda self: self._set)
    __repr__ = lambda self: "Model(%r, %r, %r)" % (self.a, self.b, self.c)


class Own:
    pass


class Text(str):
    pass


class Broken(dict):
    def __len__(self):
        raise RuntimeError


Pair = collections.namedtuple("Pair", "a b")
loop = [1]
loop.append(loop)
deep = []
for _ in range(3000):
    deep = [deep]


def write(v, **more):
    return W["write"](v, **more)


def back(r):
    names = dict(globals())
    for module, name, used in r["imports"]:
        exec("from %s import %s as %s" % (module, name, used) if name else "import %s as %s" % (module, used), names)
    return eval(r["code"], names)


hours = d.timezone(d.timedelta(hours=2))
for v in [
    1, -1.5, float("nan"), float("-inf"), 1j, complex("inf"), True, None, "\u0454'\n\"\\", "\ud800", b"x\0", bytearray(b"y"), (1,), (), [], {}, set(), {3, 1}, frozenset({1}),
    {"a": [1, {"b": (2,)}], ("t", 1): None}, range(3), slice(1, None), collections.deque([1], 3), collections.Counter("aab"), collections.defaultdict(list, {"a": [1]}),
    collections.OrderedDict(a=1), d.datetime(2024, 1, 2, 3, 4, tzinfo=d.timezone.utc), d.datetime(2024, 1, 2, 3, 4, 5, 6, tzinfo=hours, fold=1), d.date(2024, 1, 1), d.time(1, 2),
    d.timedelta(days=-1, seconds=5), d.timedelta(), d.timezone(d.timedelta(hours=2), "X"), decimal.Decimal("1.10"), decimal.Decimal("NaN"), fractions.Fraction(1, 3), uuid.UUID(int=5),
    pathlib.Path("a/b"), pathlib.PurePosixPath("/x"), re.compile("a", re.I | re.S), re.compile("(?i)a"), re.compile(b"a"), Color.RED, Mode.A | Mode.B, Mode(0),
    Point(1, [Point(2)]), Pair(1, [2]), Model(1, "b"), Model(1, "b", 2), ValueError("x", 2), print, Color, [[1.5] * 50] * 3, {"k" * 60: "v" * 60, "n": list(range(100))},
]:
    r = write(v)
    assert not r["todo"], r
    assert repr(back(r)) == repr(v), (r["code"], v)
    assert all(len(line) <= 88 or len(line) < 200 and "vvv" in line for line in r["code"].split("\n")), r["code"]

for v in [Own(), Text("x"), Odd(), Broken(), loop, deep, lambda: 1, [0] * 6000, "x" * 300000, 1 << 20000, re]:
    r = write([v, 7])
    assert r["code"].rstrip("]\n ,").endswith("7") and len(r["todo"]) == 1 and r["todo"][0][0] in r["code"], r
    try:
        back(r)
        raise SystemExit("the code hides what is missing: %s" % r["code"][:200])
    except NameError:
        pass

r = write({"password": "x", "api_key": None, "n": 1, "url": "postgres://u:p@h/x", "t": "ghp_" + "a" * 36}, hide=True)
assert r["code"] == "{'password': TODO_1, 'api_key': None, 'n': 1, 'url': TODO_2, 't': TODO_3}", r
assert write(Point(1), main="shop.app")["imports"] == [("shop.app", "Point", "Point")]
print("ok")
