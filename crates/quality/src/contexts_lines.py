# The lines one test ran, by file: read from the database an earlier run with coverage left.
import json
import sqlite3
import sys

job = json.load(sys.stdin)
db = sqlite3.connect("file:" + job["data"].replace("%", "%25").replace("?", "%3f").replace("#", "%23") + "?mode=ro", uri=True)


def is_it(name):
    return name == job["test"] or name.startswith(job["test"] + "[")


ids = {i for i, name in db.execute("select id, context from context") if name and is_it(name)}
files = dict(db.execute("select id, path from file").fetchall())
found = {}
for file_id, context, bits in db.execute("select file_id, context_id, numbits from line_bits"):
    if context in ids:
        lines = found.setdefault(files[file_id], set())
        lines.update(8 * i + bit for i, byte in enumerate(bits) for bit in range(8) if byte >> bit & 1)
for file_id, context, a, b in db.execute("select file_id, context_id, fromno, tono from arc"):
    if context in ids:
        found.setdefault(files[file_id], set()).update(n for n in (a, b) if n > 0)
json.dump({path: sorted(lines) for path, lines in found.items()}, sys.stdout)
