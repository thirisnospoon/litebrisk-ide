# Which tests ran the given lines: read from the database an earlier run with coverage left.
import json
import os
import sqlite3
import sys

job = json.load(sys.stdin)
wanted = {os.path.normcase(os.path.abspath(p)): set(lines) for p, lines in job["files"].items()}
db = sqlite3.connect("file:" + job["data"].replace("%", "%25").replace("?", "%3f").replace("#", "%23") + "?mode=ro", uri=True)
found = set()
for file_id, path in db.execute("select id, path from file").fetchall():
    lines = wanted.get(os.path.normcase(os.path.abspath(path)))
    if not lines:
        continue
    for context, bits in db.execute("select context_id, numbits from line_bits where file_id = ?", (file_id,)):
        if any(n // 8 < len(bits) and bits[n // 8] >> (n % 8) & 1 for n in lines):
            found.add(context)
    for context, a, b in db.execute("select context_id, fromno, tono from arc where file_id = ?", (file_id,)):
        if a in lines or b in lines:
            found.add(context)
names = [name for i, name in db.execute("select id, context from context") if i in found and name]
json.dump(sorted(names), sys.stdout)
