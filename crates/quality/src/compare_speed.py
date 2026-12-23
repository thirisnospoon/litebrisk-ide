"""Measures two pieces of code in turns. Reads {"setup", "a", "b", "seconds", "memory"} as
JSON from stdin and writes one JSON line with the time of every round after MARK."""

import gc
import io
import json
import os
import sys
import time

MARK = "-- litebrisk speed --"


def build(setup, code, name):
    """A function that runs the code `_n` times and returns the seconds it took. The setup
    runs inside it, so the code reads local names, as it does in a function."""

    def indent(text):
        return "".join("    " + line if line.strip() else line for line in text.splitlines(True)) + "\n"

    # Compiled alone first, so an error names a line of the person's own code.
    compile(setup, "<setup>", "exec")
    compile(code, name, "exec")
    text = "def _inner(_n, _timer):\n" + indent(setup) + "    _i = None\n    _t0 = _timer()\n    for _i in range(_n):\n"
    text += indent(indent(code or "pass")) + "        pass\n    return _timer() - _t0\n"
    space = {"__name__": "__compare__"}
    exec(compile(text, name, "exec"), space)
    return space["_inner"]


def calibrate(run, target):
    n = 1
    while True:
        took = run(n, time.perf_counter)
        if took >= target or n >= 10**9:
            return n, took
        n = min(n * 10, max(n + 1, int(n * target / took * 1.1))) if took > 0 else n * 10


def peak(run):
    import tracemalloc

    tracemalloc.start()
    try:
        run(1, time.perf_counter)
        return tracemalloc.get_traced_memory()[1]
    finally:
        tracemalloc.stop()


def measure(job):
    runs = [build(job["setup"], job[k], "<%s>" % k.upper()) for k in "ab"]
    rounds = 30
    seconds = job["seconds"]
    # The first calls fill caches and are not counted.
    counts = [calibrate(run, min(0.02, seconds / rounds / 4))[0] for run in runs]
    gc.collect()
    gc.disable()
    times = ([], [])
    start = time.perf_counter()
    for i in range(200):
        # Who goes first changes every round.
        for k in (0, 1) if i % 2 else (1, 0):
            times[k].append(runs[k](counts[k], time.perf_counter) / counts[k])
        if i >= 4 and time.perf_counter() - start > seconds:
            break
    gc.enable()
    out = {"a": times[0], "b": times[1], "counts": counts, "python": sys.version.split()[0]}
    if job["memory"]:
        out["memory"] = [peak(run) for run in runs]
    return out


def main():
    job = json.loads(sys.stdin.buffer.read().decode("utf-8"))
    # What the measured code prints is not our answer.
    answer = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(os.open(os.devnull, os.O_WRONLY), 1)
    sys.stdin = io.StringIO()
    sys.path.insert(0, os.getcwd())
    try:
        out = measure(job)
    except BaseException as e:
        out = {"error": "%s: %s" % (type(e).__name__, e)}
        import traceback

        tb = traceback.extract_tb(e.__traceback__)
        mine = [f for f in tb if f.filename in ("<A>", "<B>", "<SETUP>", "<setup>")]
        if mine:
            out["where"] = mine[-1].filename.strip("<>").upper()
        elif isinstance(e, SyntaxError) and e.filename:
            out["where"] = e.filename.strip("<>").upper()
            out["line"] = e.lineno
    answer.write("\n" + MARK + json.dumps(out) + "\n")
    answer.flush()


main()
