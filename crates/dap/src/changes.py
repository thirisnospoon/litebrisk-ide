"""Stops the debugged program when a value changes, or records the values it takes: Litebrisk IDE puts
this module into the program and calls add, enable, remove, clear, take and history. debugpy cannot do it itself, so before each line of
the user's own code the watched values are compared with what they were (sys.monitoring).

A value has changed when a name, attribute or item holds something else, or when the items of the
list, dict or set in it do (the first 1000 are compared). No code of the program runs for the
comparison."""
import ast
import json
import sys
import threading
import types
from collections import deque
from itertools import islice
from operator import is_

NONE = type("none", (), {"__repr__": lambda self: "(none)"})()
PLAIN = (int, float, complex, str, bytes, bool, type(None))
ITEMS = 1000
SHOWN = 200
KEPT = 1000  # the last values of a recording

monitoring = getattr(sys, "monitoring", None)
if monitoring:
    E = monitoring.events
    EVERYWHERE = E.LINE | E.PY_RESUME | E.PY_THROW | E.PY_YIELD | E.PY_RETURN | E.PY_UNWIND
watches = {}  # by the number Litebrisk IDE gave
done = {}  # recordings whose time is over
news = []  # what take() tells
mine = {}  # whether a code object is the user's own, by its id: hashing the object itself is slow
seen = []  # those code objects, so that no other gets an id of theirs
last = None  # the line of the user's code that runs now: (code, line, thread's number)
tool = None
active = []  # the watches that are on
local = set()  # code objects with events of their own


class Watch:
    def __init__(self, number, get, frame, only, until):
        self.number = number
        self.get = get
        self.frame = frame  # of a function's variable
        self.until = until  # the watch ends when this frame does
        self.only = only  # nothing outside this frame can change it
        self.on = True
        self.last = last  # the line that runs now in the frame, if only that one is looked at
        self.old = keep(get())
        self.values = None  # of a recording: (file, line, value), the last ones
        self.total = 0

    def record(self, code, line, value):
        self.total += 1
        self.values.append((code.co_filename, line, shown(value)))


def keep(value):
    return value.copy() if type(value) in (list, dict, set, bytearray, deque) else value


def same(old, new):
    if type(new) is not type(old):
        return False
    kind = type(new)
    if kind in PLAIN:
        return new is old or new == old or (new != new and old != old)
    if kind in (list, deque, dict, tuple, set, bytearray):
        if len(new) != len(old):
            return False
        if kind is bytearray or kind is set:
            return new == old
        if kind is tuple:
            return new is old or all(islice(map(same, old, new), ITEMS))
        if not all(islice(map(is_, old, new), ITEMS)):
            return False
        return kind is not dict or all(islice(map(is_, old.values(), new.values()), ITEMS))
    return new is old


def shown(value):
    try:
        if type(value) in (list, tuple, set, deque) and len(value) > SHOWN:
            value = list(islice(value, SHOWN))
        elif type(value) is dict and len(value) > SHOWN:
            value = dict(islice(value.items(), SHOWN))
        elif type(value) in (str, bytes, bytearray):
            value = value[:SHOWN + 1]
        text = repr(value)
    except Exception as e:
        text = "<%s: %s>" % (type(value).__name__, type(e).__name__)
    return text if len(text) <= SHOWN else text[:SHOWN] + "\u2026"


# --- What to look at ---------------------------------------------------------------------

class No(Exception):
    pass


def place(expr, frame):
    """(how to read the value of `expr`, its frame if a call's variable, whether only this frame can change it)"""
    node = ast.parse(expr.strip(), mode="eval").body

    def value_of(n):
        return eval(compile(ast.Expression(n), "<value>", "eval"), frame.f_globals, frame.f_locals)

    if isinstance(node, ast.Name):
        name, code = node.id, frame.f_code
        if name in frame.f_locals and code.co_flags & 1:  # a function: its variables are in the frame
            get = lambda: frame.f_locals.get(name, NONE)
            shared = name in code.co_cellvars or name in code.co_freevars
            return get, frame, not shared and type(get()) in PLAIN
        names = frame.f_locals if name in frame.f_locals else frame.f_globals
        if name not in names:
            raise No("missing")
        return lambda: names.get(name, NONE), None, False
    if isinstance(node, ast.Attribute):
        return attribute(value_of(node.value), node.attr), None, False
    if isinstance(node, ast.Subscript):
        return item(value_of(node.value), value_of(node.slice)), None, False
    raise No("expression")


def attribute(owner, name):
    is_class = isinstance(owner, type)
    found = NONE
    for c in type.__getattribute__(owner if is_class else type(owner), "__mro__"):
        if name in c.__dict__:
            found = c.__dict__[name]
            break
    if is_class:
        return lambda: owner.__dict__.get(name, NONE)
    if type(found) is types.MemberDescriptorType:  # __slots__
        def slot():
            try:
                return found.__get__(owner)
            except AttributeError:
                return NONE
        return slot
    if hasattr(type(found), "__set__"):
        raise No("computed")
    try:
        names = object.__getattribute__(owner, "__dict__")
    except AttributeError:
        raise No("computed") from None
    if name not in names and (found is NONE or hasattr(type(found), "__get__")):
        raise No("computed")
    return lambda: names.get(name, found)


def item(owner, key):
    if isinstance(owner, dict):
        return lambda: dict.get(owner, key, NONE)
    if isinstance(owner, (list, deque)) and isinstance(key, int):
        read = list.__getitem__ if isinstance(owner, list) else deque.__getitem__

        def at():
            try:
                return read(owner, key)
            except IndexError:
                return NONE
        return at
    raise No("items")


# --- Looking -----------------------------------------------------------------------------

def is_mine(frame):
    code = frame.f_code
    own = mine.get(id(code))
    if own is None:
        db = debugger()
        own = db is not None and db.get_file_type(frame) is None
        if own and db.is_files_filter_enabled:
            own = not db.apply_files_filter(frame, code.co_filename, False)
        mine[id(code)] = own
        seen.append(code)
    return own


def debugger():
    pydevd = sys.modules.get("pydevd")
    db = pydevd and pydevd.get_global_debugger()
    return None if db is None or db.pydb_disposed else db


def look(frame, event):
    """Stops here if a value is not what it was."""
    changed = False
    for w in list(active):
        if w.only and w.frame is not frame:
            continue
        try:
            new = w.get()
            if same(w.old, new):
                continue
        except RuntimeError:  # another thread is changing it right now
            new = w.get()
        code, line, ident = w.last if w.only else last
        w.only = w.only and type(new) in PLAIN
        if w.values is not None:
            w.record(code, line, new)
            w.old = keep(new)
            continue
        thread = threading._active.get(ident)
        news.append({"id": w.number, "old": shown(w.old), "new": shown(new), "path": code.co_filename, "line": line, "thread": thread and thread.name})
        w.old = keep(new)
        changed = True
    if changed:
        stop(frame, event)


def stop(frame, event):
    db = debugger()
    if db is None:
        return clear()
    thread = threading.current_thread()
    info = db.set_additional_thread_info(thread)
    info.trace_suspend_type = "sys_monitor"
    db.set_suspend(thread, 111)  # CMD_SET_BREAK
    db.do_wait_suspend(thread, frame, event, None)
    settle()


def runs(frame):
    """The line of the user's code that runs from now on, in `frame` or above it."""
    global last
    while frame is not None and not is_mine(frame):
        frame = frame.f_back
    if frame is not None:
        last = (frame.f_code, frame.f_lineno, threading.get_ident())
        for w in active:
            if w.frame is frame:
                w.last = last


def on_line(code, line):
    """Before every line: as quick as it can be."""
    global last
    own = mine.get(id(code))
    if not own:
        if own is False or not is_mine(sys._getframe(1)):
            return monitoring.DISABLE
    now = (code, line, threading.get_ident())
    for w in active:
        if w.only:
            frame = sys._getframe(1)
            if w.frame is not frame:
                continue
        try:
            new = w.get()
            if new is w.old or same(w.old, new):
                if w.only:
                    w.last = now
                continue
        except RuntimeError:  # another thread is changing it right now
            pass
        look(sys._getframe(1), "line")
        return runs(sys._getframe(1))
    last = now


def on_resume(code, offset):
    if not is_mine(sys._getframe(1)):
        return monitoring.DISABLE
    resumed(sys._getframe(1))


def on_throw(code, offset, exception):  # this one and PY_UNWIND cannot be switched off for a place
    if is_mine(sys._getframe(1)):
        resumed(sys._getframe(1))


def resumed(frame):
    look(frame, "line")
    runs(frame)


def on_yield(code, offset, value):
    frame = sys._getframe(1)
    if not is_mine(frame):
        return monitoring.DISABLE
    look(frame, "return")
    runs(frame.f_back)


def on_return(code, offset, value):
    if not is_mine(sys._getframe(1)):
        return monitoring.DISABLE
    ended(sys._getframe(1))


def on_unwind(code, offset, exception):
    if is_mine(sys._getframe(1)):
        ended(sys._getframe(1))


def ended(frame):
    look(frame, "return")
    recorded = False
    for number, w in list(watches.items()):
        if w.until is frame:
            del watches[number]
            news.append({"id": number, "ended": True})
            if w.values is not None:
                w.until = w.frame = w.get = w.old = None
                done[number] = w
                recorded = True
    if recorded:  # after this there may be no moment to read them
        stop(frame, "return")
    runs(frame.f_back)
    if not watches:
        settle()


def settle():
    """Asks for as few events as the watches need."""
    global tool, active
    active = [w for w in watches.values() if w.on]
    if tool is None:
        return
    everywhere = any(not w.only for w in active)
    codes = set() if everywhere else {w.frame.f_code for w in active}
    monitoring.set_events(tool, EVERYWHERE if everywhere else E.PY_UNWIND if active else 0)
    for code in codes | local:
        monitoring.set_local_events(tool, code, E.LINE | E.PY_RETURN if code in codes else 0)
    local.clear()
    local.update(codes)
    if not active:
        monitoring.free_tool_id(tool)
        tool = None


def start():
    global tool
    if tool is None:
        for number in (4, 3, 5):
            try:
                monitoring.use_tool_id(number, "Litebrisk IDE")
                break
            except ValueError:
                pass
        else:
            raise No("busy")
        tool = number
        for event, call in ((E.LINE, on_line), (E.PY_RESUME, on_resume), (E.PY_THROW, on_throw), (E.PY_YIELD, on_yield), (E.PY_RETURN, on_return), (E.PY_UNWIND, on_unwind)):
            monitoring.register_callback(tool, event, call)
    settle()


# --- Called by Litebrisk IDE -------------------------------------------------------------

def answer(what):
    return json.dumps(what).encode().hex()


def add(number, expr, record=False):
    if monitoring is None:
        return answer({"error": "version", "text": "%d.%d" % sys.version_info[:2]})
    try:
        frame = asked_in()
        get, of, only = place(expr, frame)
        runs(frame)
        until = of
        if record and of is None:
            until, above = frame, frame
            while above is not None:
                until, above = above if is_mine(above) else until, above.f_back
        w = watches[number] = Watch(number, get, of, only, until)
        if record:
            w.values = deque(maxlen=KEPT)
            w.record(frame.f_code, frame.f_lineno, w.old)
        start()
    except No as e:
        watches.pop(number, None)
        return answer({"error": str(e)})
    except Exception as e:
        watches.pop(number, None)
        return answer({"error": "other", "text": "%s: %s" % (type(e).__name__, e)})
    return answer({"value": shown(w.old), "function": of.f_code.co_name if of else None, "only": only})


def asked_in():
    """The frame debugpy evaluates in now. It tells its clients other numbers than its own."""
    f = sys._getframe(1)
    while f is not None:
        if f.f_code.co_name == "evaluate_expression" and "frame" in f.f_locals:
            return f.f_locals["frame"]
        f = f.f_back
    raise No("frame")


def enable(number, on):
    w = watches.get(number)
    if w is not None and w.on != on:
        w.on = on
        w.old = keep(w.get())
        start()


def history(number):
    w = watches.get(number) or done.get(number)
    if w is None:
        return answer(None)
    files = list(dict.fromkeys(v[0] for v in w.values))
    return answer({"total": w.total, "files": files, "values": [[files.index(f), line, value] for f, line, value in w.values]})


def remove(number):
    watches.pop(number, None)
    done.pop(number, None)
    settle()


def clear():
    watches.clear()
    done.clear()
    settle()


def take():
    out = news[:]
    del news[:]
    return answer(out)
