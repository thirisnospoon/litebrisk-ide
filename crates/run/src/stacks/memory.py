# What the program holds in memory, for "Find Memory Leaks". As a part of the hook it waits on a
# socket of this computer for the IDE to ask; in a debugger the IDE calls `answer` itself.
# Allocations are traced from the first question on, so the program runs at its own speed until
# then, and what is traced later is what came since and is still there.
import gc
import json
import os
import sys

MANY = 1000000  # objects: with more, strings and numbers are not counted (it takes seconds)
LINES = 3000
OURS = ("tracemalloc.py", "sitecustomize.py", "memory.py", "<litebrisk", "_pydev", "pydevd", "debugpy", "<frozen")


def ours(name):
    return any(o in name for o in OURS)


def look(start_over=False):
    import tracemalloc

    traced = tracemalloc.is_tracing() and not start_over
    lines = []
    if traced:
        here = {}
        for s in tracemalloc.take_snapshot().statistics("lineno"):
            f = s.traceback[0]
            if not ours(f.filename):
                here[f.filename, f.lineno] = (s.size, s.count)
        lines = [[f, n, size, count] for (f, n), (size, count) in sorted(here.items(), key=lambda i: -i[1][0])[:LINES]]
        del here
    gc.collect()
    objects = gc.get_objects()
    types, names, seen = {}, {}, set()
    many = len(objects) > MANY
    size_of = sys.getsizeof

    def add(o):
        t = type(o)
        try:
            size = size_of(o)
        except Exception:  # an object's own __sizeof__
            size = 0
        c = types.get(t)
        if c is None:
            types[t] = [1, size]
        else:
            c[0] += 1
            c[1] += size

    for o in objects:
        if o is types or o is seen or o is names:
            continue
        add(o)
        if not many:
            for r in gc.get_referents(o):
                if not gc.is_tracked(r) and id(r) not in seen:
                    seen.add(id(r))
                    add(r)
    del objects, seen
    for t, (count, size) in types.items():
        module = getattr(t, "__module__", None)
        name = getattr(t, "__qualname__", None) or t.__name__
        if not isinstance(module, str) or ours(module):
            continue
        name = name if module == "builtins" else module + "." + name
        c = names.setdefault(name, [0, 0])  # two classes can have one name
        c[0] += count
        c[1] += size
    if not traced:
        if tracemalloc.is_tracing():
            tracemalloc.clear_traces()
        else:
            tracemalloc.start()
    return {"pid": os.getpid(), "traced": traced, "all": not many, "types": names, "lines": lines}


def answer(start_over=False):
    return json.dumps(look(start_over)).encode().hex()


def wait(folder):
    import socket
    import threading

    server = socket.socket()
    server.bind(("127.0.0.1", 0))
    server.listen(2)
    # Only who can read this folder of the user's may ask.
    token = os.urandom(16).hex()
    path = os.path.join(folder, "%d.port" % os.getpid())
    with open(path + ".part", "w") as f:
        f.write("%d %s" % (server.getsockname()[1], token))
    os.replace(path + ".part", path)

    def serve():
        while True:
            try:
                s, _ = server.accept()
            except OSError:
                return
            try:
                s.settimeout(5)
                asked = b""
                while not asked.endswith(b"\n") and len(asked) < 200:
                    part = s.recv(200)
                    if not part:
                        break
                    asked += part
                words = asked.decode("ascii", "replace").split()
                if len(words) == 2 and words[0] == token:
                    s.settimeout(60)
                    s.sendall(json.dumps(look(words[1] == "first")).encode() + b"\n")
            except Exception:
                pass
            finally:
                s.close()

    threading.Thread(target=serve, name="Litebrisk IDE", daemon=True).start()


if os.environ.get("LITEBRISK_IDE_MEMORY") and __name__ == "_litebrisk_ide_memory":
    wait(os.environ["LITEBRISK_IDE_MEMORY"])
