# On the path of the Python programs Litebrisk IDE runs, as their sitecustomize: "Show
# Threads" can then ask a program what its threads are doing. Nothing runs until it is asked.
# The other parts of the hook (crash.py, prints.py, memory.py) lie beside it and are read when the
# environment asks for them.
# A sitecustomize of the user's own still runs.


def _install():
    import os
    import sys

    here = os.environ.get("LITEBRISK_IDE_STACKS")
    if not here or sys.version_info < (3, 7):
        return
    if sys.platform == "win32":
        _windows(here, os, sys)
    else:
        _unix(here, os, sys)


def _note(here, os, text):
    """Tells the IDE how to ask this process; gone with the process."""
    import atexit

    path = os.path.join(here, "%d.how" % os.getpid())
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)
    me = os.getpid()

    def forget():
        if os.getpid() == me:
            for name in (path, path[:-4] + ".txt"):
                try:
                    os.remove(name)
                except OSError:
                    pass

    atexit.register(forget)


def _unix(here, os, sys):
    # A signal handler written in C: it answers also while the program is stuck in native code.
    import faulthandler
    import signal

    number = getattr(signal, "SIGINFO", None) or signal.SIGRTMAX - 3

    def listen():
        path = os.path.join(here, "%d.txt" % os.getpid())
        out = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_APPEND, 0o600)
        faulthandler.register(number, file=out, all_threads=True, chain=False)
        _note(here, os, "signal %d %d" % (number, out))

    listen()
    os.register_at_fork(after_in_child=listen)


def _windows(here, os, sys):
    # Windows has no such signals: a thread waits on a pipe, which costs nothing. It is not one
    # of `threading`'s, so the program does not see it in its list.
    import _thread
    import _winapi

    pipe = "\\\\.\\pipe\\litebrisk-stacks-%d" % os.getpid()

    def listen():
        # Inbound, the first and only one of this name, for this machine only.
        return _winapi.CreateNamedPipe(pipe, 1 | 0x80000, 8, 1, 0, 0, 0, 0)

    def wait(handle):
        while True:
            _winapi.ConnectNamedPipe(handle, False)
            _winapi.CloseHandle(handle)
            path = os.path.join(here, "%d.txt" % os.getpid())
            try:
                with open(path + ".part", "w", encoding="utf-8", errors="backslashreplace", newline="\n") as f:
                    f.write(_look(sys, _thread.get_ident()))
                os.replace(path + ".part", path)
            except Exception:
                pass
            handle = listen()

    _thread.start_new_thread(wait, (listen(),))
    _note(here, os, "pipe " + pipe)


def _look(sys, me):
    lines = []

    def text(s):
        return " ".join(str(s).split())

    def frame(code, line):
        lines.append("frame\t%s\t%d\t%s" % (text(code.co_filename), line or 0, text(getattr(code, "co_qualname", code.co_name))))

    threading = sys.modules.get("threading")
    known = dict(getattr(threading, "_active", None) or {})
    main = getattr(threading, "_main_thread", None)
    loops = []
    for ident, top in sys._current_frames().items():
        if ident == me:
            continue
        t = known.get(ident)
        kind = "main" if t is not None and t is main else "thread"
        lines.append("%s\t%d\t%s" % (kind, ident, text(t.name) if t is not None else ""))
        n = 0
        while top is not None and n < 2000:
            frame(top.f_code, top.f_lineno)
            if top.f_code.co_name in ("run_forever", "run") and top.f_globals.get("__name__") in ("asyncio.base_events", "asyncio.runners"):
                owner = top.f_locals.get("self")
                if owner is not None:
                    loops.append(getattr(owner, "_loop", owner))
            top = top.f_back
            n += 1
    tasks = getattr(sys.modules.get("asyncio"), "tasks", None)
    found = []
    for name in ("_all_tasks", "_scheduled_tasks", "_eager_tasks"):
        for _ in range(10):
            try:
                found.extend(t for t in list(getattr(tasks, name, ())) if t not in found)
                break
            except RuntimeError:  # it changed meanwhile
                pass
    if sys.version_info >= (3, 14):  # the tasks are not in a list of Python's any more
        for loop in loops:
            found.extend(t for t in tasks.all_tasks(loop) if t not in found)
    for t in found:
        if t.done():
            continue
        lines.append("task\t%d\t%s" % (id(t), text(t.get_name() if hasattr(t, "get_name") else "")))
        # From the coroutine down to what it waits for; the innermost comes first here.
        chain, at = [], t.get_coro()
        while at is not None and len(chain) < 2000:
            f = getattr(at, "cr_frame", None) or getattr(at, "gi_frame", None) or getattr(at, "ag_frame", None)
            if f is not None:
                chain.append((f.f_code, f.f_lineno))
            at = getattr(at, "cr_await", None) or getattr(at, "gi_yieldfrom", None) or getattr(at, "ag_await", None)
        for code, line in reversed(chain):
            frame(code, line)
    return "\n".join(lines + ["end\n"])


def _parts():
    import os

    here = os.path.dirname(os.path.abspath(__file__))
    for var, name in (("LITEBRISK_IDE_CRASHES", "crash.py"), ("LITEBRISK_IDE_PRINTS", "prints.py"), ("LITEBRISK_IDE_MEMORY", "memory.py")):
        if os.environ.get(var):
            path = os.path.join(here, name)
            try:
                with open(path, encoding="utf-8") as f:
                    exec(compile(f.read(), path, "exec"), {"__name__": "_litebrisk_ide_" + name[:-3], "__file__": path})
            except Exception:
                pass


def _next():
    """The sitecustomize this one stands before."""
    import sys

    here = __file__.replace("\\", "/").rpartition("/")[0]
    sys.path[:] = [p for p in sys.path if p.replace("\\", "/") != here]
    mine = sys.modules.pop("sitecustomize", None)
    try:
        import sitecustomize  # noqa: F401
    except ImportError as e:
        if getattr(e, "name", None) not in (None, "sitecustomize"):
            raise
        sys.modules["sitecustomize"] = mine


try:
    _install()
except Exception:
    pass
_parts()
_next()
