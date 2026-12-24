"""Runs a program and writes down which types came into the project's functions and out of
them. Arguments: the file to write, the project folder, then what Python itself would get
("-m" and a module, or a script) with its arguments.

Only the names of types are kept, never values. A function is looked at for its first LIMIT
calls; with Python 3.12 or newer it costs nothing after that."""

import atexit
import json
import os
import sys
import threading
import types

LIMIT = 200
# Without sys.monitoring every call of the program costs time: after so many it stops looking.
EVENTS = 3_000_000
ELEMENTS = 20
DEPTH = 3
OPTIMIZED, VARARGS, VARKW, GENERATOR, COROUTINE, ASYNC_GENERATOR = 0x01, 0x04, 0x08, 0x20, 0x80, 0x200
SKIP = ("site-packages", "dist-packages", ".venv", "venv", "node_modules")

out, root = sys.argv[1], os.path.realpath(sys.argv[2])
prefix = os.path.normcase(root) + os.sep
pid = os.getpid()
lock = threading.Lock()
records = {}
modules = {}
names = {}
stopped = False


def inside(path):
    """The path in the project, or None for code that is not its own."""
    if not path or path.startswith("<"):
        return None
    full = os.path.realpath(path)
    if not os.path.normcase(full).startswith(prefix):
        return None
    rel = full[len(prefix):].replace(os.sep, "/")
    return None if any(part in SKIP for part in rel.split("/")) else rel


class Record:
    def __init__(self, code, rel):
        self.code = code
        self.rel = rel
        self.calls = 0
        count = code.co_argcount + code.co_kwonlyargcount
        self.params = list(code.co_varnames[:count])
        self.stars = {}
        if code.co_flags & VARARGS:
            self.stars[code.co_varnames[count]] = "*"
            self.params.append(code.co_varnames[count])
            count += 1
        if code.co_flags & VARKW:
            self.stars[code.co_varnames[count]] = "**"
            self.params.append(code.co_varnames[count])
        self.seen = {name: {} for name in self.params}
        self.returns = {}
        self.yields = {}


def record_of(code):
    """The record of a function of the project; False for any other code."""
    r = records.get(code)
    if r is None:
        # Not `<lambda>`, `<module>`, `<listcomp>`, nor the body of a class.
        function = code.co_flags & OPTIMIZED and not code.co_name.startswith("<")
        rel = inside(code.co_filename) if function else None
        r = records[code] = Record(code, rel) if rel else False
    return r


def public_name(t):
    """`module:Name` a program would import the type by; "?" when there is none."""
    module, name = getattr(t, "__module__", None), getattr(t, "__qualname__", "?")
    if not isinstance(module, str) or "<" in name:
        return "?"
    if module == "builtins":
        return name if hasattr(__builtins__, name) else "?"
    if module.startswith("pathlib") and name in ("PosixPath", "WindowsPath"):
        return "pathlib:Path"
    if module.startswith("unittest.mock") or module == "mock":
        return "mock"
    at = sys.modules.get(module)
    rel = inside(getattr(at, "__file__", None))
    if rel:
        modules[module] = rel
        return module + ":" + name
    top = name.split(".")[0]
    parts = module.split(".")
    # `pandas.core.frame:DataFrame` is `pandas:DataFrame` for everybody else.
    for n in range(1, len(parts) + 1):
        short = ".".join(parts[:n])
        found = vars(sys.modules[short]).get(top) if short in sys.modules else None
        if found is t or (found is not None and "." in name and getattr(found, "__module__", None) == module):
            if not any(p.startswith("_") for p in parts[:n]):
                return short + ":" + name
    if module.startswith("_") and vars(sys.modules.get(module[1:], types)).get(top) is t:
        return module[1:] + ":" + name
    return "?" if any(p.startswith("_") for p in parts) or top.startswith("_") else module + ":" + name


def union(values, depth):
    """One type for the elements; "!" for none, "?" when it cannot be told."""
    if not values:
        return "!"
    found = []
    for v in values:
        d = describe(v, depth)
        if d == "?":
            return d
        if d not in found:
            found.append(d)
    return " | ".join(sorted(found)) if len(found) <= 4 else "?"


def first(items):
    out = []
    for i in items:
        out.append(i)
        if len(out) == ELEMENTS:
            break
    return out


def describe(v, depth=DEPTH):
    """The type of a value as an annotation. Looks into plain containers only: reading others
    could run the program's own code."""
    if v is None:
        return "None"
    t = type(v)
    if t in (list, set, frozenset) and depth:
        return "%s[%s]" % (t.__name__, union(first(v), depth - 1))
    if t is dict and depth:
        items = first(v.items())
        return "dict[%s, %s]" % (union([k for k, _ in items], depth - 1), union([x for _, x in items], depth - 1))
    if t is tuple and depth:
        if not v:
            return "tuple[!, ...]"
        parts = [describe(x, depth - 1) for x in first(v)]
        if len(v) > 3:
            return "tuple[%s, ...]" % (parts[0] if len(set(parts)) == 1 else "?")
        return "tuple[%s]" % ", ".join(parts)
    if issubclass(t, type):
        return "type[%s]" % public_name(v)
    if t in (types.FunctionType, types.BuiltinFunctionType, types.MethodType):
        return "collections.abc:Callable"
    if t is types.GeneratorType:
        return "collections.abc:Iterator"
    if t is types.CoroutineType:
        return "collections.abc:Awaitable"
    name = names.get(t)
    if name is None:
        name = names[t] = public_name(t)
    return name


def note(counts, v):
    try:
        d = describe(v)
    except Exception:
        # A dict changed by another thread, a type that breaks when asked for its name.
        d = "?"
    with lock:
        counts[d] = counts.get(d, 0) + 1


def look(r, frame):
    values = frame.f_locals
    for name in r.params:
        if name in values:
            v = values[name]
            star = r.stars.get(name)
            if star:
                for x in first(v if star == "*" else v.values()):
                    note(r.seen[name], x)
            else:
                note(r.seen[name], v)


def watch_monitoring():
    mon = sys.monitoring
    tool = next((i for i in (4, 3, 5, 2, 1) if mon.get_tool(i) is None), None)
    if tool is None:
        return watch_profile()
    mon.use_tool_id(tool, "litebrisk-types")
    E = mon.events

    def start(code, _):
        r = record_of(code)
        if not r or r.calls >= LIMIT:
            return mon.DISABLE
        r.calls += 1
        look(r, sys._getframe(1))

    def leave(code, _, value):
        r = record_of(code)
        if not r or r.calls > LIMIT:
            return mon.DISABLE
        if not code.co_flags & (GENERATOR | ASYNC_GENERATOR):
            note(r.returns, value)
        if r.calls >= LIMIT:
            return mon.DISABLE

    def give(code, _, value):
        r = record_of(code)
        if not r or not code.co_flags & (GENERATOR | ASYNC_GENERATOR) or sum(r.yields.values()) >= LIMIT:
            return mon.DISABLE
        note(r.yields, value)

    mon.register_callback(tool, E.PY_START, start)
    mon.register_callback(tool, E.PY_RETURN, leave)
    mon.register_callback(tool, E.PY_YIELD, give)
    mon.set_events(tool, E.PY_START | E.PY_RETURN | E.PY_YIELD)

    def stop():
        mon.set_events(tool, 0)
        mon.free_tool_id(tool)

    return stop


def watch_profile():
    from opcode import opmap

    left = [EVENTS]
    yielding = opmap["YIELD_VALUE"]
    # The event is the same when an exception leaves the function or an `await` waits.
    returning = [opmap[n] for n in ("RETURN_VALUE", "RETURN_CONST") if n in opmap]

    def event(frame, what, value):
        global stopped
        left[0] -= 1
        if left[0] < 0:
            stopped = True
            sys.setprofile(None)
            return
        if what != "call" and what != "return":
            return
        code = frame.f_code
        r = records.get(code)
        if r is None:
            r = record_of(code)
        if not r:
            return
        generator = code.co_flags & (GENERATOR | ASYNC_GENERATOR)
        if what == "call":
            # A generator or a coroutine that goes on is not another call.
            again = code.co_flags & (GENERATOR | ASYNC_GENERATOR | COROUTINE) and frame.f_lineno != code.co_firstlineno
            if r.calls < LIMIT and not again:
                r.calls += 1
                look(r, frame)
        elif what == "return":
            last = code.co_code[frame.f_lasti] if frame.f_lasti >= 0 else None
            if generator and last == yielding and sum(r.yields.values()) < LIMIT:
                note(r.yields, value)
            elif not generator and last in returning and sum(r.returns.values()) < LIMIT:
                note(r.returns, value)

    threading.setprofile(event)
    sys.setprofile(event)

    def stop():
        sys.setprofile(None)
        threading.setprofile(None)

    return stop


def write():
    # A process the program forked ends here too.
    if os.getpid() != pid:
        return
    stop()
    found = []
    for r in list(records.values()):
        if r and r.calls:
            code = r.code
            kind = "asyncgen" if code.co_flags & ASYNC_GENERATOR else "gen" if code.co_flags & GENERATOR else ""
            found.append(
                {
                    "file": r.rel,
                    "name": getattr(code, "co_qualname", code.co_name),
                    "line": code.co_firstlineno,
                    "calls": r.calls,
                    "kind": kind,
                    "params": [[n, r.seen[n]] for n in r.params],
                    "returns": r.returns,
                    "yields": r.yields,
                }
            )
    with open(out + ".tmp", "w", encoding="utf-8") as f:
        json.dump({"limit": LIMIT, "stopped": stopped, "modules": modules, "functions": found}, f)
    os.replace(out + ".tmp", out)


def run(args):
    global stop
    module = args[0] == "-m"
    sys.argv = args[1:] if module else args
    if module:
        import runpy

        sys.path[0] = os.getcwd()
        stop = watch()
        runpy.run_module(args[1], run_name="__main__", alter_sys=True)
        return
    script = args[0]
    sys.path[0] = os.path.dirname(os.path.realpath(script))
    with open(script, "rb") as f:
        code = compile(f.read(), script, "exec")
    main = types.ModuleType("__main__")
    main.__file__ = script
    main.__builtins__ = __builtins__
    # Kept: what runs at exit still needs its names.
    sys.modules["__main__"] = main
    stop = watch()
    exec(code, main.__dict__)


def watch():
    return watch_monitoring() if hasattr(sys, "monitoring") else watch_profile()


def stop():
    pass


atexit.register(write)
try:
    run(sys.argv[3:])
except SystemExit:
    raise
except BaseException as e:
    # The traceback the program would have without this file.
    tb = e.__traceback__
    while tb is not None and tb.tb_frame.f_code.co_filename == __file__:
        tb = tb.tb_next
    sys.excepthook(type(e), e.with_traceback(tb), tb)
    sys.exit(130 if isinstance(e, KeyboardInterrupt) else 1)
