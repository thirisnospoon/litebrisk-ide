# Litebrisk IDE Python Console backend. Requests come as JSON lines on stdin:
#   {"op": "run", "code": "..."}    run a statement block (the last expression is echoed);
#                                   with "file" and "line" (0-based): lines of that file
#   {"op": "eval", "code": "...", "file": "...", "line": 3}
#                                   the same for a value shown beside the code: answered with
#                                   a "value" event (see inline_value.py) before "done"
#   {"op": "check", "code": "..."}  is the code a complete statement?
#   {"op": "input", "text": "..."}  a line for a pending input() call
#   {"op": "interrupt"}             KeyboardInterrupt in the running code (the session stays)
# Replies and events go to stdout as "\x1e<kind> <json>\n"; anything else on stdout is the
# program's own output. stderr from Python code is sent in-band as "err" events so it keeps
# its order with stdout.
import ast
import builtins
import codeop
import json
import os
import queue
import signal
import sys
import threading
import traceback
import types

sys.path.insert(0, os.getcwd())
try:
    sys.stdout.reconfigure(newline="\n")  # no \r\n from Windows text mode
except (AttributeError, ValueError):
    pass

_out = sys.stdout
_stdin = sys.stdin


def _send(kind, payload):
    _out.write("\x1e" + kind + " " + json.dumps(payload) + "\n")
    _out.flush()


class _Err:
    encoding = "utf-8"

    def write(self, s):
        if s:
            _send("err", s)
        return len(s)

    def flush(self):
        pass

    def isatty(self):
        return False


sys.stderr = _Err()


# Requests are read by a thread so that "interrupt" arrives while code runs; the rest go
# through this queue (None: stdin closed).
_requests = queue.Queue()
_busy = threading.Event()


def _reader():
    for line in _stdin:
        try:
            req = json.loads(line)
        except ValueError:
            continue
        if req.get("op") == "interrupt":
            if _busy.is_set():
                # The C-level handler also wakes time.sleep() and blocking waits.
                signal.raise_signal(signal.SIGINT)
            continue
        _requests.put(req)
    _requests.put(None)


def _next_request():
    # A timeout keeps the wait interruptible on Windows.
    while True:
        try:
            return _requests.get(timeout=0.2)
        except queue.Empty:
            pass


def _input(prompt=""):
    sys.stdout.flush()
    _send("input", str(prompt))
    while True:
        req = _next_request()
        if req is None:
            raise EOFError
        if req.get("op") == "input":
            return req.get("text", "")


builtins.input = _input


def _no_input(prompt=""):
    raise EOFError("input() needs the Python Console: run the line there")


class _Quitter:
    # site's exit() closes sys.stdin first, which would wait for the reader thread's lock.
    def __init__(self, name):
        self.name = name

    def __repr__(self):
        return "Use %s() to end the console" % self.name

    def __call__(self, code=None):
        raise SystemExit(code)


builtins.exit = _Quitter("exit")
builtins.quit = _Quitter("quit")
ns = {"__name__": "__main__", "__builtins__": builtins}


def _variables():
    out = []
    for name, value in list(ns.items()):
        if name.startswith("_") or isinstance(value, types.ModuleType):
            continue
        if callable(value) and getattr(value, "__module__", None) == "builtins":
            continue
        try:
            text = repr(value)
        except Exception as e:  # noqa: BLE001
            text = "<repr failed: %s>" % e
        if len(text) > 300:
            text = text[:300] + "…"
        size = None
        try:
            if isinstance(value, (list, tuple, dict, set, str, bytes)):
                size = len(value)
        except Exception:  # noqa: BLE001
            pass
        out.append([name, type(value).__name__, text, size])
    out.sort(key=lambda v: v[0].lower())
    return out


def _run(src, name="<console>", line=0):
    # Empty lines in front give the code its line numbers in the file.
    src = "\n" * line + src
    try:
        tree = ast.parse(src, name, "exec")
    except SyntaxError:
        traceback.print_exception(*sys.exc_info()[:2], None)
        return
    last = None
    if tree.body and isinstance(tree.body[-1], ast.Expr):
        last = ast.Interactive(body=[tree.body.pop()])
    try:
        if tree.body:
            exec(compile(tree, name, "exec"), ns)
        if last is not None:
            exec(compile(last, name, "single"), ns)
    except SystemExit:
        raise
    except BaseException:
        etype, value, tb = sys.exc_info()
        # Drop this function's own frame from the traceback.
        traceback.print_exception(etype, value, tb.tb_next if tb else None)


def _main():
    signal.signal(signal.SIGINT, signal.default_int_handler)
    threading.Thread(target=_reader, daemon=True).start()
    _send("ready", {"version": sys.version.split()[0], "executable": sys.executable})
    while True:
        try:
            req = _next_request()
        except KeyboardInterrupt:
            continue  # a late interrupt after the command ended
        if req is None:
            break
        op = req.get("op")
        if op == "check":
            src = req.get("code", "")
            try:
                # "single" like the REPL: a compound statement waits for an empty line.
                complete = codeop.compile_command(src, "<console>", "single") is not None
            except (SyntaxError, ValueError, OverflowError):
                complete = True  # running it shows the error
            _send("check", {"complete": complete})
        elif op == "eval":
            builtins.input = _no_input
            _busy.set()
            try:
                value = evaluate(req.get("code", ""), ns, req.get("file", "<value>"), req.get("line", 0))
            except KeyboardInterrupt:
                # Raised outside the user's code.
                value = {"kind": "error", "text": "KeyboardInterrupt", "full": "KeyboardInterrupt"}
            finally:
                _busy.clear()
                builtins.input = _input
            sys.stdout.flush()
            _send("value", value)
            _send("done", {"vars": _variables()})
        elif op == "run":
            _busy.set()
            try:
                _run(req.get("code", ""), req.get("file", "<console>"), req.get("line", 0))
            except SystemExit:
                _busy.clear()
                _send("done", {"vars": _variables(), "exit": True})
                break
            except KeyboardInterrupt:
                # Raised outside the user's code (between bytecodes of _run itself).
                print("KeyboardInterrupt", file=sys.stderr)
            finally:
                _busy.clear()
            sys.stdout.flush()
            _send("done", {"vars": _variables()})


_main()
# The reader thread holds stdin's lock: a normal shutdown would wait for it forever.
sys.stdout.flush()
os._exit(0)
