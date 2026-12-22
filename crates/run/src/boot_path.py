import sys

# With -c the working directory comes first on sys.path: a project file named like a standard
# module (types.py, json.py) must not replace what Litebrisk IDE's own code imports next.
if sys.path and sys.path[0] in ("", "."):
    sys.path.pop(0)
