# Litebrisk IDE's live results: runs a scratch file again and again and says what each line
# gave. Requests come as JSON lines on stdin, {"id": 3, "code": "...", "file": "..."}; answers
# go to stdout, one JSON object per line:
#   {"ev": "ready", "pid": 4711}
#   {"ev": "lines", "id": 3, "items": [[line, kind, text, full]], "at": 7}
#                              lines that got a value ("value") or raised ("error") since the
#                              last one, and the line that runs now; all lines are 0-based
#   {"ev": "syntax", "id": 3, "line": 4, "message": "..."}      nothing was run
#   {"ev": "done", "id": 3, "ms": 12, "clean": true}            false: threads still run
# The code gets no input and no console: its own output is shown at the lines that print.
import builtins
import json
import linecache
import os
import queue
import threading
import time
import types

_channel = os.fdopen(os.dup(1), "w", encoding="utf-8", newline="\n")
_requests_in = os.fdopen(os.dup(0), "r", encoding="utf-8")
# What the code starts writes to the real streams: they must not carry the answers.
_null = os.open(os.devnull, os.O_RDWR)
for _fd in (0, 1, 2):
    os.dup2(_null, _fd)

# How many values of one line are kept, and how many of them are shown beside it.
KEPT = 50
SHOWN = 5
_PLAIN = (int, float, complex, str, bytes, bool, type(None))
_lock = threading.Lock()
_formatting = threading.local()


def _send(**ev):
    _channel.write(json.dumps(ev) + "\n")
    _channel.flush()


class _Line:
    """What one line gave: its first values as text, the last one, and how many."""

    def __init__(self):
        self.first = []
        self.last = None
        self.count = 0
        self.partial = ""
        self.error = None

    def add(self, value, text=None):
        self.count += 1
        if len(self.first) < KEPT:
            self.first.append(text or (short(value), full(value)))
        # A long loop does not pay for the text of each value; the last one is made when it
        # is shown.
        elif text or type(value) in _PLAIN or self.count > 1000:
            self.last = (text, value)
        else:
            self.last = ((short(value), full(value)), None)

    def item(self, number):
        if self.error:
            return [number, "error", *self.error]
        values = list(self.first)
        count = self.count
        if self.partial:
            count += 1
            values.append((one_line(self.partial), self.partial))
        if self.last:
            text, value = self.last
            values.append(text or (short(value), full(value)))
        if count == 1:
            return [number, "value", *values[0]]
        texts = [v[0] for v in values]
        if len(texts) > SHOWN + 1:
            texts = texts[:SHOWN] + ["…", texts[-1]]
        whole = [v[1] for v in values]
        if count > len(whole):
            whole.insert(-1, "…")
        return [number, "value", one_line(" | ".join(texts)) + "  ×%d" % count, "\n".join(whole)[:FULL]]


class _Run:
    def __init__(self, request):
        self.id = request["id"]
        self.file = request["file"]
        self.code = request["code"]
        self.lines = {}
        self.dirty = set()
        self.over = threading.Event()

    def line_of(self, frame):
        while frame is not None:
            if frame.f_code.co_filename == self.file:
                return frame.f_lineno - 1
            frame = frame.f_back
        return None

    def value(self, number, value):
        # A __repr__ of the file itself is instrumented too.
        if not getattr(_formatting, "on", False):
            _formatting.on = True
            try:
                with _lock:
                    self.lines.setdefault(number, _Line()).add(value)
                    self.dirty.add(number)
            finally:
                _formatting.on = False
        return value

    def printed(self, text):
        number = self.line_of(sys._getframe(2))
        if number is None or getattr(_formatting, "on", False):
            return
        with _lock:
            line = self.lines.setdefault(number, _Line())
            *whole, line.partial = (line.partial + text).split("\n")
            line.partial = line.partial[:FULL]
            for s in whole:
                line.add(None, (one_line(s), s[:FULL]))
            self.dirty.add(number)

    def report(self, at=None):
        _formatting.on = True
        try:
            with _lock:
                items = [self.lines[n].item(n) for n in sorted(self.dirty)]
                self.dirty.clear()
        finally:
            _formatting.on = False
        _send(ev="lines", id=self.id, items=items, at=at)

    def reporter(self, thread):
        while not self.over.wait(0.25):
            self.report(self.line_of(sys._current_frames().get(thread)))

    def failed(self, skip):
        text, trace = error(skip)
        tb = sys.exc_info()[2]
        number = None
        while tb is not None:
            if tb.tb_frame.f_code.co_filename == self.file:
                number = tb.tb_lineno - 1
            tb = tb.tb_next
        with _lock:
            line = self.lines.setdefault(number or 0, _Line())
            line.error = (text, trace)
            self.dirty.add(number or 0)


class _Out:
    """The code's stdout and stderr."""

    encoding = "utf-8"
    errors = "replace"
    newlines = None
    closed = False

    def write(self, s):
        if not isinstance(s, str):
            raise TypeError("write() argument must be str, not " + type(s).__name__)
        if _run[0] is not None and s:
            _run[0].printed(s)
        return len(s)

    def writelines(self, lines):
        for s in lines:
            self.write(s)

    def flush(self):
        pass

    def isatty(self):
        return False

    def writable(self):
        return True


class _In:
    """No input: a loop over sys.stdin ends at once."""

    encoding = "utf-8"
    closed = False

    def read(self, *_):
        return ""

    readline = read

    def readlines(self, *_):
        return []

    def __iter__(self):
        return iter(())

    def isatty(self):
        return False


def _input(prompt="", /):
    raise EOFError("input() gets no answer in live results")


_run = [None]
_VALUE = "__litebrisk_value__"


class _Instrument(ast.NodeTransformer):
    """Passes the values of statements through `_VALUE`, which records them."""

    def shown(self, at, value):
        call = ast.Call(ast.Name(_VALUE, ast.Load()), [ast.Constant(at.lineno - 1), value], [])
        return ast.copy_location(call, value)

    def visit_Expr(self, node):
        plain = isinstance(node.value, ast.Constant)  # a docstring, `...`
        self.generic_visit(node)
        if not plain:
            node.value = self.shown(node, node.value)
        return node

    def assigned(self, node):
        # A constant is on the line already.
        plain = node.value is None or isinstance(node.value, ast.Constant)
        self.generic_visit(node)
        if not plain:
            node.value = self.shown(node, node.value)
        return node

    visit_Assign = visit_AnnAssign = assigned

    def visit_Return(self, node):
        self.generic_visit(node)
        if node.value is not None:
            node.value = self.shown(node, node.value)
        return node

    visit_Yield = visit_Return

    def visit_AugAssign(self, node):
        self.generic_visit(node)
        if not isinstance(node.target, ast.Name):
            return node
        name = ast.copy_location(ast.Name(node.target.id, ast.Load()), node.target)
        return [node, ast.copy_location(ast.Expr(self.shown(node, name)), node)]

    def loop(self, node):
        self.generic_visit(node)
        names = [n for n in ast.walk(node.target) if isinstance(n, (ast.Name, ast.Attribute, ast.Subscript))]
        if names and all(isinstance(n, ast.Name) for n in names):
            loads = [ast.copy_location(ast.Name(n.id, ast.Load()), n) for n in names]
            value = loads[0] if len(loads) == 1 else ast.copy_location(ast.Tuple(loads, ast.Load()), node.target)
            node.body.insert(0, ast.copy_location(ast.Expr(self.shown(node, value)), node.target))
        return node

    visit_For = visit_AsyncFor = loop


def _record(number, value):
    run = _run[0]
    if run is None:
        return value
    if value is None:
        return None
    return run.value(number, value)


def _forget_modules(before, folders):
    """The project's modules are imported anew next time, as their files may change; what is
    installed stays loaded."""
    for name, module in list(sys.modules.items()):
        if name in before:
            continue
        file = getattr(module, "__file__", None)
        path = os.path.normcase(os.path.abspath(file)) if isinstance(file, str) else ""
        if "site-packages" not in path and any(path.startswith(f + os.sep) for f in folders):
            del sys.modules[name]


def _execute(run):
    started = time.monotonic()
    try:
        tree = _Instrument().visit(ast.parse(run.code, run.file))
        code = compile(ast.fix_missing_locations(tree), run.file, "exec", dont_inherit=True)
    except (SyntaxError, ValueError, RecursionError, MemoryError) as e:
        line = getattr(e, "lineno", None) or 1
        _send(ev="syntax", id=run.id, line=line - 1, message=getattr(e, "msg", None) or str(e) or type(e).__name__)
        return
    linecache.cache[run.file] = (len(run.code), None, [s + "\n" for s in run.code.split("\n")], run.file)
    main = types.ModuleType("__main__")
    main.__file__ = run.file
    folder = os.path.dirname(run.file)
    cwd = os.getcwd()
    saved = dict(os.environ), list(sys.path), set(sys.modules), sys.modules["__main__"], sys.stdout, sys.stderr, sys.stdin
    sys.modules["__main__"] = main
    sys.path[:0] = [folder] if folder == cwd else [folder, cwd]
    sys.argv = [run.file]
    sys.stdout, sys.stderr, sys.stdin = _Out(), _Out(), _In()
    _run[0] = run
    reporter = threading.Thread(target=run.reporter, args=(threading.get_ident(),), daemon=True)
    threads = set(threading.enumerate()) | {reporter}
    reporter.start()
    try:
        exec(code, main.__dict__)
    except SystemExit as e:
        if e.code not in (None, 0):
            run.failed(1)
    except BaseException:  # noqa: BLE001
        run.failed(1)
    run.over.set()
    reporter.join()
    run.report()
    _run[0] = None
    sys.stdout, sys.stderr, sys.stdin = saved[4:]
    sys.modules["__main__"] = saved[3]
    sys.path[:] = saved[1]
    os.environ.clear()
    os.environ.update(saved[0])
    os.chdir(cwd)
    _forget_modules(saved[2], [os.path.normcase(os.path.abspath(f)) for f in (cwd, folder)])
    main.__dict__.clear()
    _send(ev="done", id=run.id, ms=int((time.monotonic() - started) * 1000), clean=set(threading.enumerate()) <= threads)


def _read(requests):
    for line in _requests_in:
        requests.put(json.loads(line))
    # Litebrisk IDE is gone, or it ended this mode: whatever runs now ends too.
    os._exit(0)


def _main():
    builtins.input = _input
    setattr(builtins, _VALUE, _record)
    requests = queue.Queue()
    threading.Thread(target=_read, args=(requests,), daemon=True).start()
    _send(ev="ready", pid=os.getpid())
    while True:
        _execute(_Run(requests.get()))


_main()
