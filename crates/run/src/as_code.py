"""Writes a value as Python code that makes an equal one. Litebrisk IDE puts this module into the
debugged program, and into the hook that keeps the arguments of a failed call.

Only types whose code is known are written. Anything else is a name that does not exist (TODO_1), so
that the code fails until a person fills it in; `todo` says what stood there. Nothing is imported,
and the program's own code runs only where a value can be read in no other way."""
import json
import re
import sys

WIDTH = 88
ITEMS = 5000  # values in all
TEXT = 200000  # characters of one string
DEPTH = 40

SECRET_NAME = re.compile(r"(?i)passw|pwd|secret|token|api_?key|private_?key|credential|authorization|cookie|session_?id")
SECRET_TEXT = re.compile(
    r"\b(sk-|gh[opusr]_|github_pat_|glpat-|xox[abpre]-|xapp-|[sr]k_(live|test)_|AKIA|ASIA|AIza|hf_|npm_|pypi-|SG\.|dop_v1_|eyJ[\w-]+\.eyJ)"
    r"|-----BEGIN [A-Z ]*PRIVATE KEY|://[^/\s:@]+:[^/\s@]+@"
)


class Writer:
    def __init__(self, main=None, hide=False):
        self.main = main  # what `__main__` is called when it is imported
        self.hide = hide  # leave a place for what looks like a secret
        self.imports = []  # (module, name, the name used); no name for the module itself
        self.todo = []  # (name, type, why)
        self.left = ITEMS
        self.above = []  # ids of the containers being written

    # --- Names ---

    def place(self, value, why):
        name = "TODO_%d" % (len(self.todo) + 1)
        self.todo.append((name, kind(value), why))
        return name

    def name(self, thing):
        """How a class or a function is called in the code; None when it cannot be imported."""
        module, path = getattr(thing, "__module__", None), getattr(thing, "__qualname__", None)
        if type(module) is not str or type(path) is not str or "<" in path:
            return None
        found = sys.modules.get(module)
        for part in path.split("."):
            found = getattr(found, part, None)
        if found is not thing:
            return None
        if module == "builtins":
            return path
        if module == "__main__":
            if self.main is None:
                return path
            module = self.main
        elif module == "_pydatetime":
            module = "datetime"
        top, dot, rest = path.partition(".")
        return self.imported(module, top) + dot + rest

    def imported(self, module, name):
        used = [u for _, _, u in self.imports]
        for m, n, u in self.imports:
            if (m, n) == (module, name):
                return u
        as_, k = name, 2
        while as_ in used:
            as_, k = "%s_%d" % (name, k), k + 1
        self.imports.append((module, name, as_))
        return as_

    def module(self, name, as_):
        if (name, "", as_) not in self.imports:
            self.imports.append((name, "", as_))
        return as_

    # --- Values ---

    def write(self, value, name=""):
        """A piece of code: a string, or (opening, [(prefix, piece)], closing)."""
        if self.hide and secret(name, value):
            return self.place(value, "it looks like a secret")
        self.left -= 1
        t = type(value)
        if value is None or value is Ellipsis or value is NotImplemented or t in (bool, int):
            if t is int and value.bit_length() > 14000:  # longer ones Python itself refuses to write
                return self.place(value, "it is too long")
            return repr(value)
        if t is float:
            return repr(value) if value - value == 0 else "float(%r)" % repr(value)
        if t is complex:
            if value.real - value.real == 0 and value.imag - value.imag == 0:
                return repr(value)
            return ("complex(", [("", self.write(value.real)), ("", self.write(value.imag))], ")")
        if t in (str, bytes, bytearray):
            return repr(value) if len(value) <= TEXT else self.place(value, "it is %d long" % len(value))
        if isinstance(value, type) or type(value).__name__ in ("function", "builtin_function_or_method"):
            return self.name(value) or self.place(value, "it has no name to import it by")
        if id(value) in self.above:
            return self.place(value, "it contains itself")
        if len(self.above) >= DEPTH:
            return self.place(value, "it is nested too deeply")
        try:
            size = len(value) if isinstance(value, (list, tuple, set, frozenset, dict)) or t.__name__ == "deque" else 0
        except Exception:
            size = 0
        if size > self.left:
            return self.place(value, "it has %d items" % size)
        self.above.append(id(value))
        mark = len(self.imports), len(self.todo)
        try:
            return self.known(t, value)
        except Exception as e:
            del self.imports[mark[0]:], self.todo[mark[1]:]
            return self.place(value, "reading it failed: %s" % type(e).__name__)
        finally:
            self.above.pop()

    def items(self, values):
        return [("", self.write(v)) for v in values]

    def pairs(self, d):
        out = []
        for k, v in d.items():
            key = self.write(k)
            out.append((flat(key) + ": ", self.write(v, k if type(k) is str else "")))
        return out

    def named(self, values):
        return [(k + "=", self.write(v, k)) for k, v in values]

    def call(self, cls, args):
        name = self.name(cls)
        return (name + "(", args, ")") if name else self.place_of(cls, "its class has no name to import it by")

    def place_of(self, cls, why):
        name = "TODO_%d" % (len(self.todo) + 1)
        self.todo.append((name, "%s.%s" % (cls.__module__, cls.__qualname__), why))
        return name

    def known(self, t, value):
        if t is list:
            return ("[", self.items(value), "]")
        if t is tuple:
            return ("(", self.items(value), ",)" if len(value) == 1 else ")")
        if t is dict:
            return ("{", self.pairs(value), "}")
        if t in (set, frozenset):
            if not value:
                return t.__name__ + "()"
            inner = ("{", [("", p) for p in sorted((self.write(v) for v in value), key=flat)], "}")
            return inner if t is set else ("frozenset(", [("", inner)], ")")
        if t in (range, slice):
            return repr(value)
        module, name = t.__module__, t.__qualname__
        if module in ("datetime", "_pydatetime"):
            return self.moment(name, value)
        if module in ("decimal", "_pydecimal") and name == "Decimal":
            return self.imported("decimal", "Decimal") + "(%r)" % str(value)
        if (module, name) == ("fractions", "Fraction"):
            return self.imported(module, name) + "(%d, %d)" % (value.numerator, value.denominator)
        if (module, name) == ("uuid", "UUID"):
            return self.imported(module, name) + "(%r)" % str(value)
        if module.startswith("zoneinfo") and name == "ZoneInfo" and value.key:
            return self.imported("zoneinfo", name) + "(%r)" % value.key
        if module.partition(".")[0] == "pathlib" and name in PATHS:
            return self.imported("pathlib", "Path" if name in ("PosixPath", "WindowsPath") else name) + "(%r)" % value.as_posix()
        if (module, name) == ("re", "Pattern"):
            return self.pattern(value)
        if module == "collections":
            return self.collection(name, value)
        enum = sys.modules.get("enum")
        if enum and isinstance(value, enum.Enum):
            return self.member(enum, t, value)
        if module.partition(".")[0] == "numpy":
            return self.array(value)
        if isinstance(value, tuple) and type(getattr(t, "_fields", None)) is tuple and t.__len__ is tuple.__len__:
            return self.call(t, self.named(zip(t._fields, tuple.__iter__(value))))
        fields = self.fields(t, value)
        if fields is not None:
            return self.call(t, self.named(fields))
        if isinstance(value, BaseException) and t.__init__ in PLAIN_ERRORS and not vars(value):
            return self.call(t, self.items(value.args))
        return self.place(value, "its type has no code that is known to make it")

    def moment(self, name, v):
        parts = {
            "date": ("year", "month", "day"),
            "time": ("hour", "minute", "second", "microsecond"),
            "datetime": ("year", "month", "day", "hour", "minute", "second", "microsecond"),
        }.get(name)
        if name == "timedelta":
            args = [("%s=" % n, repr(x)) for n, x in (("days", v.days), ("seconds", v.seconds), ("microseconds", v.microseconds)) if x]
            return (self.imported("datetime", name) + "(", args, ")")
        if name == "timezone":
            zone = self.imported("datetime", name)
            if v is type(v).utc:
                return zone + ".utc"
            offset, label = v.utcoffset(None), v.tzname(None)
            named = label != type(v)(offset).tzname(None)
            return (zone + "(", [("", self.moment("timedelta", offset))] + [("", repr(label))] * named, ")")
        if parts is None:
            return self.place(v, "its type has no code that is known to make it")
        values = [getattr(v, p) for p in parts]
        least = 3 if name == "date" else 5 if name == "datetime" else 2
        while len(values) > least and not values[-1]:
            values.pop()
        args = [("", repr(x)) for x in values]
        if getattr(v, "tzinfo", None) is not None:
            args.append(("tzinfo=", self.write(v.tzinfo)))
        if getattr(v, "fold", 0):
            args.append(("fold=", "1"))
        return (self.imported("datetime", name) + "(", args, ")")

    def pattern(self, v):
        self.module("re", "re")
        flags = [f for f, bit in FLAGS if v.flags & bit]
        args = [("", repr(v.pattern))] + ([("", " | ".join("re." + f for f in flags))] if flags else [])
        return ("re.compile(", args, ")")

    def collection(self, name, v):
        made = self.imported("collections", name) if name in ("deque", "OrderedDict", "Counter", "defaultdict") else None
        if name == "deque":
            return (made + "(", [("", ("[", self.items(v), "]"))] + ([("maxlen=", repr(v.maxlen))] if v.maxlen is not None else []), ")")
        if name in ("OrderedDict", "Counter"):
            return (made + "(", [("", ("{", self.pairs(v), "}"))] if v else [], ")")
        if name == "defaultdict":
            return (made + "(", [("", self.write(v.default_factory)), ("", ("{", self.pairs(v), "}"))], ")")
        return self.place(v, "its type has no code that is known to make it")

    def member(self, enum, t, v):
        cls = self.name(t)
        if cls is None:
            return self.place(v, "its class has no name to import it by")
        name = getattr(v, "_name_", None)
        if name is not None and name in t.__members__:
            return "%s.%s" % (cls, name)
        if isinstance(v, enum.Flag):  # several at once, or none
            return "%s(%r)" % (cls, v._value_)
        return self.place(v, "it is not a member of its class")

    def array(self, v):
        t = type(v)
        if t.__name__ == "ndarray":
            if v.size > self.left:
                return self.place(v, "it has %d items" % v.size)
            if v.dtype.kind not in "biufcSU":
                return self.place(v, "its items are of a type that is not known")
            made = self.module("numpy", "np") + ".array("
            code = (made, [("", self.write(v.tolist())), ("dtype=", repr(v.dtype.str if v.dtype.kind in "SU" else v.dtype.name))], ")")
            # An empty list says nothing of the other dimensions.
            return code if v.size else flat(code) + ".reshape(%r)" % (tuple(v.shape),)
        if getattr(getattr(v, "dtype", None), "kind", "") not in tuple("biufcSU"):
            return self.place(v, "its type has no code that is known to make it")
        return (self.module("numpy", "np") + "." + t.__name__ + "(", [("", self.write(v.item()))], ")")

    def fields(self, t, value):
        """(name, value) of what a dataclass, a Pydantic model or an attrs class is made from."""
        own = getattr(t, "__dataclass_fields__", None)
        if type(own) is dict and getattr(getattr(t, "__dataclass_params__", None), "init", False) and made_by(t, "dataclass"):
            shown = [f for f in own.values() if f._field_type.name == "_FIELD" and f.init]
            if any(f._field_type.name == "_FIELD_INITVAR" for f in own.values()):
                return None
            return [(f.name, getattr(value, f.name)) for f in shown]
        model = getattr(t, "model_fields", None) if hasattr(t, "__pydantic_core_schema__") else getattr(t, "__fields__", None) if hasattr(t, "__fields_set__") else None
        if type(model) is dict:
            data = value.__dict__
            given = getattr(value, "__pydantic_fields_set__", None) or getattr(value, "__fields_set__", None) or model
            config = getattr(t, "model_config", None) or {}
            by_name = config.get("populate_by_name") or config.get("validate_by_name") or getattr(getattr(t, "__config__", None), "allow_population_by_field_name", False)
            out = []
            for name, field in model.items():
                if name in data and (name in given or not same_default(field, data[name])):
                    called = name if by_name else getattr(field, "validation_alias", None) or getattr(field, "alias", None) or name
                    if type(called) is not str or not called.isidentifier():
                        return None
                    out.append((called, data[name]))
            return out + list((getattr(value, "__pydantic_extra__", None) or {}).items())
        attrs = t.__dict__.get("__attrs_attrs__")
        if attrs is not None and made_by(t, "attr"):
            return [(getattr(a, "alias", None) or a.name.lstrip("_"), getattr(value, a.name)) for a in attrs if a.init]
        return None


FLAGS = (("IGNORECASE", 2), ("LOCALE", 4), ("MULTILINE", 8), ("DOTALL", 16), ("VERBOSE", 64), ("ASCII", 256))
PATHS = ("Path", "PosixPath", "WindowsPath", "PurePath", "PurePosixPath", "PureWindowsPath")
PLAIN_ERRORS = (BaseException.__init__, Exception.__init__, ValueError.__init__, KeyError.__init__, TypeError.__init__, RuntimeError.__init__, OSError.__init__)


def made_by(t, maker):
    """The class's __init__ is the one written for it, not one of its author's."""
    init = getattr(t, "__init__", None)
    code = getattr(init, "__code__", None)
    file = getattr(code, "co_filename", "")
    return file == "<string>" if maker == "dataclass" else "attrs generated" in file


def same_default(field, value):
    default = getattr(field, "default", field)
    return type(default) is type(value) and type(value) in (type(None), bool, int, float, str) and default == value


def kind(value):
    t = type(value)
    return t.__qualname__ if t.__module__ in ("builtins", "__main__") else "%s.%s" % (t.__module__, t.__qualname__)


def secret(name, value):
    if type(name) is str and SECRET_NAME.search(name) and type(value) not in (bool, int, float, type(None)):
        return True
    if type(value).__name__ in ("SecretStr", "SecretBytes"):
        return True
    return type(value) in (str, bytes) and bool(SECRET_TEXT.search(value if type(value) is str else value.decode("latin-1")))


# --- Lines -------------------------------------------------------------------------------

def flat(piece):
    if type(piece) is str:
        return piece
    start, items, end = piece
    return start + ", ".join(p + flat(v) for p, v in items) + end


def lines(piece, indent, before, after):
    """The piece on one line if it fits, else an item on each."""
    one = flat(piece)
    if type(piece) is str or not piece[1] or indent + before + len(one) + after <= WIDTH:
        return one
    start, items, end = piece
    pad = " " * (indent + 4)
    if len(items) > 10 and all(not p and type(v) is str and len(v) < 20 for p, v in items):
        rows = [""]
        for _, v in items:
            if len(pad) + len(rows[-1]) + len(v) + 2 > WIDTH:
                rows.append("")
            rows[-1] += (" " if rows[-1] else "") + v + ","
        return start + "\n" + "".join(pad + r + "\n" for r in rows) + " " * indent + end.lstrip(",")
    return start + "\n" + "".join("%s%s%s,\n" % (pad, p, lines(v, indent + 4, len(p), 1)) for p, v in items) + " " * indent + end.lstrip(",")


def write(value, main=None, hide=False, indent=0, name=""):
    """{"code", "imports": [[module, name, as]], "todo": [[name, type, why]]}"""
    w = Writer(main, hide)
    return {"code": lines(w.write(value, name), indent, 0, 0), "imports": w.imports, "todo": w.todo}


def answer(value):
    return json.dumps(write(value)).encode("utf-8", "surrogatepass").hex()
