# Part of the hook: when the program ends with an exception, or logs one, the arguments of the
# functions of the project it went through are kept as Python code, for "Create Test from This
# Crash". Nothing runs before that. The values can be the user's data: they stay in a folder of
# the user's own, the IDE deletes them with the run, and what looks like a secret is not written.
import os
import sys

HERE = os.environ["LITEBRISK_IDE_CRASHES"]
ROOT = os.path.normcase(os.path.abspath(os.environ.get("LITEBRISK_IDE_ROOT") or os.getcwd())) + os.sep
CALLS = 5  # how far out a function that can be called is looked for
NOTES = 20  # exceptions kept of one process
LONGEST = 200000  # characters of one call
seen = set()


def own(code):
    file = os.path.normcase(os.path.abspath(code.co_filename))
    if not file.startswith(ROOT) or "site-packages" in file or "dist-packages" in file:
        return False
    prefix = os.path.normcase(sys.prefix) + os.sep
    return not (prefix.startswith(ROOT) and file.startswith(prefix))


def keep(error, trace):
    frames = []
    while trace is not None:
        if own(trace.tb_frame.f_code):
            frames.append((trace.tb_frame, trace.tb_lineno))
        trace = trace.tb_next
    key = (error, tuple((f.f_code, line) for f, line in frames[-CALLS:]))
    if not frames or key in seen or len(seen) >= NOTES:
        return
    seen.add(key)
    import json  # not at the start of every program

    writer = {"__name__": "_litebrisk_ide_as_code"}
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "as_code.py"), encoding="utf-8") as f:
        exec(compile(f.read(), "as_code.py", "exec"), writer)
    found = None
    for frame, line in reversed(frames[-CALLS:]):
        try:
            found = call(frame, writer["Writer"](main="__main__", hide=True), writer["lines"])
        except Exception:
            continue
        if found is not None:
            found.update(file=frame.f_code.co_filename, line=line)
            break
    if found is None or len(found["call"]) + len(found["subject"] or "") > LONGEST:
        return
    file, line = frames[-1][0].f_code.co_filename, frames[-1][1]
    # Python takes `__file__` away from the script before it calls `at_end`; its code still says it.
    script = sys.modules.get("__main__")
    main = getattr(script, "__file__", None) or next((f.f_code.co_filename for f, _ in frames if f.f_globals is vars(script)), "")
    path = os.path.join(HERE, "%d-%d.json" % (os.getpid(), len(seen)))
    with open(path + ".part", "w", encoding="utf-8", errors="backslashreplace") as f:
        json.dump({"error": error, "main": main and os.path.abspath(main), "file": file, "line": line, "call": found}, f)
    os.replace(path + ".part", path)


def is_of(value, code):
    """Whether what a module or a class holds under the function's name is that function."""
    value = getattr(value, "fget", None) or getattr(value, "__func__", None) or value
    for _ in range(10):
        if getattr(value, "__code__", None) is code:
            return True
        value = getattr(value, "__wrapped__", None)
        if value is None:
            return False


def call(frame, w, lines):
    """The code that calls the frame's function with the arguments it has now, None if it
    cannot be called from outside."""
    code, values = frame.f_code, frame.f_locals
    name = code.co_name
    if not name.isidentifier() or code.co_flags & 0x200 or name.startswith("__") and not name.endswith("__"):  # an async generator, a private method
        return None
    n = code.co_argcount
    names = code.co_varnames[: n + code.co_kwonlyargcount]
    only = code.co_posonlyargcount if hasattr(code, "co_posonlyargcount") else 0
    cls = how = None
    if not is_of(frame.f_globals.get(name), code):
        first = values.get(names[0]) if n else None
        for c in (first if isinstance(first, type) else type(first),):
            for base in type.mro(c) if c is not type else ():
                if is_of(vars(base).get(name), code):
                    cls, how = c, vars(base)[name]
                    break
        if cls is None:  # a static method says its class only here
            path = getattr(code, "co_qualname", "").split(".")
            cls = frame.f_globals.get(path[0]) if len(path) > 1 else None
            for part in path[1:-1]:
                cls = getattr(cls, part, None)
            if not isinstance(cls, type) or not is_of(vars(cls).get(name), code):
                return None
            how = vars(cls)[name]
        if name == "__new__" or w.name(cls) is None:
            return None
    bound = cls is not None and not isinstance(how, staticmethod)
    args = []
    for i, arg in enumerate(names):
        if i == 0 and bound:
            continue
        if arg in values:
            piece = w.write(values[arg], arg)
        else:
            piece = w.place(None, "the function deleted it")
        args.append(("" if i < only else arg + "=", piece))
    at = len(names)
    if code.co_flags & 4:  # *args
        rest = values.get(code.co_varnames[at], ())
        at += 1
        if rest:  # they follow the others by position
            args = [("", p) if i < n - bound else (a, p) for i, (a, p) in enumerate(args)]
            args[n - bound : n - bound] = [("", w.write(v)) for v in rest]
    if code.co_flags & 8:  # **kwargs
        more = values.get(code.co_varnames[at], {})
        if all(k.isidentifier() for k in more):
            args += [(k + "=", w.write(v, k)) for k, v in more.items()]
        else:
            args.append(("**", w.write(more)))
    subject = None
    if cls is None:
        target = w.imported(frame.f_globals.get("__name__") or "__main__", name)
    elif name == "__init__":
        target = w.name(cls)
    elif isinstance(how, (staticmethod, classmethod)):
        target = "%s.%s" % (w.name(cls), name)
    else:
        subject = lines(w.write(values.get(names[0])), 4, len("subject = "), 0)
        target = "subject." + name
    whole = target if isinstance(how, property) else lines((target + "(", args, ")"), 4, 0, 0)
    import dis

    changed = set()
    for i in dis.get_instructions(code):
        if i.opname.startswith(("STORE_FAST", "DELETE_FAST")):
            changed.update(i.argval if isinstance(i.argval, tuple) else (i.argval,))
    kind = "async" if code.co_flags & 0x80 else "generator" if code.co_flags & 0x20 else ""
    return {
        "name": name,
        "class": cls and cls.__name__,
        "subject": subject,
        "call": whole,
        "kind": kind,
        "imports": w.imports,
        "todo": w.todo,
        "changed": [a for a in names if a in changed],
    }


def at_end():
    error = getattr(sys, "last_exc", None) or getattr(sys, "last_value", None)
    if isinstance(error, Exception):
        try:
            keep(type(error).__name__, error.__traceback__)
        except Exception:
            pass


def watch_logging(logging):
    shown = logging.Formatter.formatException

    def formatException(self, ei):
        try:
            if isinstance(ei[1], Exception):
                keep(type(ei[1]).__name__, ei[2])
        except Exception:
            pass
        return shown(self, ei)

    logging.Formatter.formatException = formatException


class Finder:
    """Waits for the program to import `logging`: it need not be imported for this."""

    @classmethod
    def find_spec(cls, name, path=None, target=None):
        if name != "logging":
            return None
        from importlib.machinery import PathFinder

        sys.meta_path.remove(cls)
        spec = PathFinder.find_spec(name, path)
        if spec is not None and spec.loader is not None:
            run = spec.loader.exec_module

            def exec_module(module):
                run(module)
                watch_logging(module)

            spec.loader.exec_module = exec_module
        return spec


if "logging" in sys.modules:
    watch_logging(sys.modules["logging"])
else:
    sys.meta_path.insert(0, Finder)
import atexit

atexit.register(at_end)
