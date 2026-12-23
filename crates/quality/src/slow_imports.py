"""Reads a script or a module without running its `__main__` part, for `python -X importtime`.
Arguments: "script" and its path, or "module" and its name. MARK goes to stderr first: the
times before it are of Python's own start."""

import importlib
import os
import sys

MARK = "\n-- litebrisk --\n"

kind, target = sys.argv[1:3]
sys.argv = [target]
if kind == "script":
    import runpy

    sys.path[0] = os.path.dirname(os.path.abspath(target))
    sys.stderr.write(MARK)
    sys.stderr.flush()
    runpy.run_path(target, run_name="<import times>")
else:
    sys.stderr.write(MARK)
    sys.stderr.flush()
    importlib.import_module(target)
