# Litebrisk IDE's bridge to a Jupyter kernel. Runs in the project interpreter, starts an IPython
# kernel of that same interpreter through jupyter_client, and relays it as JSON lines.
#
# Requests on stdin, one per line:
#   {"op": "execute", "id": 7, "code": "..."}   run a cell (the kernel queues them)
#   {"op": "interrupt"}                         KeyboardInterrupt in the running cell
#   {"op": "restart"}                           a fresh kernel, variables gone
#   {"op": "debug", "id": 7, "cells": [{"id": 3, "code": "..."}]}
#                                               let a debugger attach, to debug cell 7
#   {"op": "complete", "id": 5, "code": "df.", "pos": 3}
#                                               names the running kernel knows at `pos`
#   {"op": "eval", "id": 6, "code": "...", "helper": "..."}
#                                               a value to show beside the code; `helper` is
#                                               the source of evaluate(code, ns)
#   {"op": "shutdown"}                          stop the kernel and exit (also on EOF)
# Events on stdout, one JSON object per line:
#   {"ev": "missing", "module": "ipykernel"}    the interpreter lacks a package
#   {"ev": "ready", "python": "3.12.1"}         the kernel answers
#   {"ev": "started", "id": 7, "count": 3}      the cell started, as In [3]
#   {"ev": "output", "id": 7, "output": {...}}  an nbformat output object
#   {"ev": "clear", "id": 7, "wait": false}     clear_output()
#   {"ev": "done", "id": 7, "status": "ok"}     finished: ok, error or aborted
#   {"ev": "debug", "id": 7, "port": 5678, "files": [{"id": 3, "path": "..."}]}
#                                               debugpy listens; the files the cells run as
#   {"ev": "debug_fail", "id": 7, "module": "debugpy" or null, "message": "..."}
#   {"ev": "complete", "id": 5, "start": 3, "end": 3, "items": [["city", "instance"]]}
#   {"ev": "value", "id": 6, "value": {...}}    what evaluate() returned
#   {"ev": "restarted"} / {"ev": "died"} / {"ev": "fail", "message": "..."}
import sys

# With -c the working directory comes first on sys.path: a project file named like a module
# the bridge imports (json.py, queue.py) must not replace it.
if sys.path and sys.path[0] in ("", "."):
    sys.path.pop(0)

import ast  # noqa: E402
import json  # noqa: E402
import os  # noqa: E402
import threading  # noqa: E402
import traceback  # noqa: E402

_out_lock = threading.Lock()
_stdout = sys.stdout


def emit(**ev):
    line = json.dumps(ev, ensure_ascii=False, default=str)
    with _out_lock:
        _stdout.write(line + "\n")
        _stdout.flush()


try:
    import ipykernel  # noqa: F401
except ImportError:
    emit(ev="missing", module="ipykernel")
    sys.exit(0)
try:
    from jupyter_client.kernelspec import KernelSpec
    from jupyter_client.manager import KernelManager
except ImportError:
    emit(ev="missing", module="jupyter_client")
    sys.exit(0)

_lock = threading.Lock()
_cells = {}  # msg_id -> {"id", "reply", "idle"}
_asked = {}  # msg_id -> what to do with the reply to a request that is not a cell
_alive = True

# Runs in the kernel: debugpy listens (once per kernel) and every cell gets the file name
# ipykernel compiles its code under, with the code in it for the debugger to show.
_DEBUG = r"""
def prepare(cells):
    import json, os
    import debugpy
    from IPython import get_ipython

    port = getattr(debugpy, "_litebrisk_port", None)
    if port is None:
        port = debugpy._litebrisk_port = debugpy.listen(("127.0.0.1", 0))[1]
    files = []
    for cell in cells:
        path = get_ipython().compile.get_code_name(cell["code"], cell["code"], 0)
        if not os.path.isabs(path):
            raise RuntimeError("debugging cells needs ipykernel 6 or newer")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(cell["code"])
        files.append({"id": cell["id"], "path": path})
    return json.dumps({"port": port, "files": files})
"""


def _ask(source, call, reply):
    """Runs `source` in the kernel in a namespace of its own, so the notebook's variables stay
    as they are, and gives `reply` what `call`, an expression over it, says in JSON; or None
    and the kernel's error."""
    expr = "(lambda ns: (exec(%r, ns), eval(%r, ns))[1])({})" % (source, call)

    def answer(content):
        r = content.get("user_expressions", {}).get("litebrisk", {})
        if r.get("status") == "ok":
            reply(json.loads(ast.literal_eval(r["data"]["text/plain"])), None)
        else:
            reply(None, r)

    with _lock:
        _asked[_kc[0].execute("", silent=True, store_history=False, allow_stdin=False, user_expressions={"litebrisk": expr})] = answer


def _ask_debug(cell, cells):
    def reply(files, error):
        if error is None:
            emit(ev="debug", id=cell, **files)
            return
        missing = "debugpy" if error.get("ename") in ("ModuleNotFoundError", "ImportError") else None
        emit(ev="debug_fail", id=cell, module=missing, message=error.get("evalue") or "the kernel did not answer")

    _ask(_DEBUG, "prepare(%r)" % (cells,), reply)


def _ask_value(id_, code, helper):
    def reply(value, error):
        if error is not None:
            text = "%s: %s" % (error.get("ename", "Error"), error.get("evalue") or "the kernel did not answer")
            value = {"kind": "error", "text": text, "full": text}
        emit(ev="value", id=id_, value=value)

    call = "__import__('json').dumps(evaluate(%r, __import__('IPython').get_ipython().user_ns, '<cell>'))" % (code,)
    _ask(helper, call, reply)


def _ask_names(id_, code, pos):
    def reply(content):
        types = {m.get("text"): m.get("type") for m in content.get("metadata", {}).get("_jupyter_types_experimental", [])}
        items = [[m, types.get(m) or ""] for m in content.get("matches", [])[:1000]]
        emit(ev="complete", id=id_, start=content.get("cursor_start", pos), end=content.get("cursor_end", pos), items=items)

    with _lock:
        _asked[_kc[0].complete(code, pos)] = reply


def _start():
    km = KernelManager()
    # This interpreter's ipykernel, whatever kernels Jupyter has registered elsewhere.
    km._kernel_spec = KernelSpec(
        # Without frozen modules a debugger sees the standard library's code.
        argv=[sys.executable, *(["-Xfrozen_modules=off"] if sys.version_info >= (3, 11) else []), "-m", "ipykernel_launcher", "-f", "{connection_file}"],
        display_name="Python 3",
        language="python",
        env={},
    )
    km.start_kernel(cwd=os.getcwd())
    kc = km.client()
    kc.start_channels()
    kc.wait_for_ready(timeout=120)
    return km, kc


def _finish(msg_id, part, status=None):
    """A cell is done once the kernel replied and went idle, in either order."""
    with _lock:
        c = _cells.get(msg_id)
        if c is None:
            return
        c[part] = True
        if status:
            c["status"] = status
        if not (c.get("reply") and c.get("idle")):
            return
        del _cells[msg_id]
    emit(ev="done", id=c["id"], status=c.get("status", "ok"))


def _iopub(kc, gen):
    while _alive and gen == _gen[0]:
        try:
            msg = kc.get_iopub_msg(timeout=0.2)
        except Exception:
            if _alive and gen == _gen[0] and not km_alive():
                _abandon_all()
                emit(ev="died")
                return
            continue
        parent = msg.get("parent_header", {}).get("msg_id")
        with _lock:
            c = _cells.get(parent)
        if c is None:
            continue
        t = msg["header"]["msg_type"]
        content = msg["content"]
        if t == "execute_input":
            emit(ev="started", id=c["id"], count=content.get("execution_count"))
        elif t == "stream":
            emit(ev="output", id=c["id"], output={"output_type": "stream", "name": content["name"], "text": content["text"]})
        elif t in ("display_data", "update_display_data"):
            emit(ev="output", id=c["id"], output={"output_type": "display_data", "data": content.get("data", {}), "metadata": content.get("metadata", {})})
        elif t == "execute_result":
            emit(
                ev="output",
                id=c["id"],
                output={"output_type": "execute_result", "data": content.get("data", {}), "metadata": content.get("metadata", {}), "execution_count": content.get("execution_count")},
            )
        elif t == "error":
            emit(ev="output", id=c["id"], output={"output_type": "error", "ename": content.get("ename", ""), "evalue": content.get("evalue", ""), "traceback": content.get("traceback", [])})
        elif t == "clear_output":
            emit(ev="clear", id=c["id"], wait=bool(content.get("wait")))
        elif t == "status" and content.get("execution_state") == "idle":
            _finish(parent, "idle")


def _shell(kc, gen):
    while _alive and gen == _gen[0]:
        try:
            msg = kc.get_shell_msg(timeout=0.2)
        except Exception:
            continue
        parent = msg.get("parent_header", {}).get("msg_id")
        with _lock:
            answer = _asked.pop(parent, None)
        if answer is not None:
            answer(msg["content"])
        elif msg["header"]["msg_type"] == "execute_reply":
            _finish(parent, "reply", msg["content"].get("status", "ok"))


_km = [None]
_kc = [None]
_gen = [0]


def km_alive():
    try:
        return _km[0] is not None and _km[0].is_alive()
    except Exception:
        return False


def _listen():
    _gen[0] += 1
    g = _gen[0]
    for f in (_iopub, _shell):
        threading.Thread(target=f, args=(_kc[0], g), daemon=True).start()


def _abandon_all():
    with _lock:
        pending = list(_cells.values())
        _cells.clear()
        _asked.clear()
    for c in pending:
        emit(ev="done", id=c["id"], status="aborted")


def main():
    global _alive
    try:
        _km[0], _kc[0] = _start()
    except Exception as e:
        emit(ev="fail", message="Cannot start the kernel: %s" % (e or type(e).__name__), detail=traceback.format_exc())
        return
    emit(ev="ready", python=sys.version.split()[0])
    _listen()
    for line in sys.stdin:
        try:
            req = json.loads(line)
        except ValueError:
            continue
        op = req.get("op")
        try:
            if op == "execute":
                msg_id = _kc[0].execute(req.get("code", ""), allow_stdin=False, stop_on_error=True)
                with _lock:
                    _cells[msg_id] = {"id": req.get("id")}
            elif op == "debug":
                _ask_debug(req.get("id"), req.get("cells", []))
            elif op == "complete":
                _ask_names(req.get("id"), req.get("code", ""), req.get("pos", 0))
            elif op == "eval":
                _ask_value(req.get("id"), req.get("code", ""), req.get("helper", ""))
            elif op == "interrupt":
                _km[0].interrupt_kernel()
            elif op == "restart":
                _gen[0] += 1  # the old listeners stop before the kernel goes away
                _abandon_all()
                _km[0].restart_kernel(now=True)
                _kc[0].stop_channels()
                _kc[0] = _km[0].client()
                _kc[0].start_channels()
                _kc[0].wait_for_ready(timeout=120)
                _listen()
                emit(ev="restarted")
            elif op == "shutdown":
                break
        except Exception as e:
            emit(ev="fail", message="%s: %s" % (type(e).__name__, e))
    _alive = False
    _abandon_all()
    try:
        _kc[0].stop_channels()
        _km[0].shutdown_kernel(now=True)
    except Exception:
        pass


main()
