# Values as they are shown beside the code: the Python Console, a notebook's kernel and live
# results run this. Texts are limited, so a value of any size stays cheap to show.
import ast
import contextlib
import itertools
import re
import reprlib
import sys
import traceback

SHORT = 300
FULL = 20000


class _Repr(reprlib.Repr):
    """repr() that reads only the beginning of a big container, in its own order."""

    def __init__(self, items, text, level):
        super().__init__()
        self.maxlist = self.maxtuple = self.maxset = self.maxfrozenset = self.maxdeque = self.maxarray = self.maxdict = items
        self.maxlevel = level
        self.text = text

    def _cut(self, s):
        return s if len(s) <= self.text else s[: self.text] + "…"

    def _quoted(self, x, level):
        return self._cut(repr(x)) if len(x) <= self.text else repr(x[: self.text]) + "…"

    repr_str = repr_bytes = repr_bytearray = _quoted

    def repr_int(self, x, level):
        # Python refuses to print an int of thousands of digits.
        return self._cut(repr(x)) if x.bit_length() < 13000 else "int of %d bits" % x.bit_length()

    def _items(self, x, level, limit, one):
        if level <= 0:
            return "…"
        parts = [one(i) for i in itertools.islice(x, limit)]
        return ", ".join(parts + ["…"] if len(x) > limit else parts)

    def repr_dict(self, x, level):
        return "{%s}" % self._items(x, level, self.maxdict, lambda k: "%s: %s" % (self.repr1(k, level - 1), self.repr1(x[k], level - 1)))

    def repr_set(self, x, level):
        return "{%s}" % self._items(x, level, self.maxset, lambda i: self.repr1(i, level - 1)) if x else "set()"

    def repr_frozenset(self, x, level):
        return "frozenset({%s})" % self._items(x, level, self.maxset, lambda i: self.repr1(i, level - 1)) if x else "frozenset()"

    def repr_instance(self, x, level):
        return self._cut(repr(x))


_short = _Repr(30, SHORT, 4)
_full = _Repr(1000, FULL, 20)


def _text(r, value):
    try:
        s = r.repr(value)
    except Exception as e:  # noqa: BLE001
        s = "<repr failed: %s>" % type(e).__name__
    # An address says nothing, and it changes with every run.
    return re.sub(r" at 0x[0-9A-Fa-f]+", "", s)


def one_line(s):
    s = " ".join(s[: SHORT * 4].split())
    return s if len(s) <= SHORT else s[:SHORT] + "…"


def short(value):
    s = _text(_short, value)
    if "\n" in s:
        # A table over several lines is told by its size.
        try:
            shape = value.shape
            columns = value.columns
            names = ", ".join(str(c) for c in itertools.islice(columns, 30))
            return one_line("%s %s: %s" % (type(value).__name__, tuple(shape), names))
        except Exception:  # noqa: BLE001
            pass
    return one_line(s)


def full(value):
    if isinstance(value, str) and "\n" in value:
        return value[:FULL] + ("…" if len(value) > FULL else "")
    return _text(_full, value)


def error(skip):
    """The exception being handled: its last line, and the traceback without its first
    `skip` frames, which are Litebrisk IDE's own."""
    kind, e, tb = sys.exc_info()
    for _ in range(skip):
        tb = tb.tb_next if tb else None
    head = traceback.format_exception_only(kind, e)[-1].strip()
    return one_line(head), "".join(traceback.format_exception(kind, e, tb))[-FULL:].strip()


class Tee:
    """Passes the output on and keeps the beginning of it."""

    def __init__(self, out):
        self.out = out
        self.kept = ""

    def write(self, s):
        if len(self.kept) < FULL:
            self.kept += s
        return self.out.write(s)

    def __getattr__(self, name):
        return getattr(self.out, name)


def _parse(code, name):
    """The code's tree; for the first line of a compound statement, the tree of its
    condition or of what it goes over. None: a line without a value."""
    text = code.strip()
    if text.endswith(":"):
        if text.startswith("elif"):
            code = code.replace("elif", "if  ", 1)
        body = "\n case _: pass" if text.startswith("match") else " pass"
        try:
            head = ast.parse(code + body, name).body[-1]
        except SyntaxError:
            return None
        value = getattr(head, "test", None) or getattr(head, "iter", None) or getattr(head, "subject", None)
        return ast.Module([ast.copy_location(ast.Expr(value), value)], []) if value is not None else None
    try:
        return ast.parse(code, name)
    except SyntaxError:
        # Part of an expression over several lines, taken out of its brackets.
        before = len(code) - len(code.lstrip("\n"))
        try:
            return ast.parse(code[:before] + "(" + code[before:] + "\n)", name)
        except SyntaxError:
            pass
        raise


def evaluate(code, ns, name="<value>", line=0):
    """Runs `code`, lines of the file `name` from `line` (0-based) on, in `ns`, and returns
    {"kind": "value", "none" (it ran, no value), "nothing" (no value to ask for) or "error",
    "text", "full"} for its last statement; "printed" when it is what the code printed."""
    own = "__litebrisk_value__"
    printed = Tee(sys.stdout)
    try:
        tree = _parse("\n" * line + code, name)
        if tree is None or not tree.body:
            return {"kind": "nothing"}
        last = tree.body[-1]
        if isinstance(last, ast.Return):
            tree.body[-1] = last = ast.copy_location(ast.Expr(last.value or ast.Constant(None)), last)
        load = None
        if isinstance(last, ast.Expr):
            tree.body[-1] = ast.copy_location(ast.Assign([ast.Name(own, ast.Store())], last.value), last)
        elif isinstance(last, (ast.Assign, ast.AnnAssign)) and last.value is not None:
            # The value itself: reading the target again could run other code.
            tree.body.insert(-1, ast.copy_location(ast.Assign([ast.Name(own, ast.Store())], last.value), last))
            last.value = ast.copy_location(ast.Name(own, ast.Load()), last.value)
        elif isinstance(last, ast.AugAssign) and isinstance(last.target, ast.Name):
            load = last.target.id
        ast.fix_missing_locations(tree)
        with contextlib.redirect_stdout(printed):
            exec(compile(tree, name, "exec", dont_inherit=True), ns)
            missing = object()
            value = ns.get(load, missing) if load else ns.pop(own, missing)
            if value is missing or value is None and printed.kept:
                if printed.kept.strip():
                    return {"kind": "value", "text": one_line(printed.kept), "full": printed.kept.strip("\n"), "printed": True}
                return {"kind": "none"}
            # What the IDE's own code made (chain_steps.py) goes back uncut.
            if getattr(type(value), "__litebrisk_whole__", False) is True:
                return {"kind": "value", "text": "", "full": str(value)}
            return {"kind": "value", "text": short(value), "full": full(value)}
    except BaseException:  # noqa: BLE001
        ns.pop(own, None)
        text, trace = error(1)
        return {"kind": "error", "text": text, "full": trace}
