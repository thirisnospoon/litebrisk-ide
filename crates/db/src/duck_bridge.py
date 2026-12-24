# Runs DuckDB statements for Litebrisk IDE: a request is a JSON line, the answer another one.
# "cancel" comes on its own while a statement runs, so requests are read in a thread.
import sys

sys.path[:] = [p for p in sys.path if p]
import json
import queue
import threading


def answer(value):
    out.write(json.dumps(value, ensure_ascii=False) + "\n")
    out.flush()


def text(v):
    if v is None or isinstance(v, str):
        return v
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (bytes, bytearray, memoryview)):
        b = bytes(v)
        return "0x" + b[:64].hex().upper() + ("…" if len(b) > 64 else "")
    if isinstance(v, (list, tuple, dict)):
        return json.dumps(v, ensure_ascii=False, default=text)
    return str(v)


def execute(r):
    cursor = db.execute(r["sql"], r["params"]) if r.get("params") else db.execute(r["sql"])
    columns = [d[0] for d in cursor.description or []]
    rows, size, truncated = [], 0, False
    limit = r["limit"]
    while columns:
        batch = cursor.fetchmany(256)
        if not batch:
            break
        for row in batch:
            if len(rows) >= limit or size > r["bytes"]:
                truncated = True
                break
            row = [text(v) for v in row]
            size += sum(len(v) + 24 if v else 24 for v in row)
            rows.append(row)
        if truncated:
            break
    return {"columns": columns, "rows": rows, "truncated": truncated}


def read(requests):
    for line in sys.stdin.buffer:
        r = json.loads(line)
        if r.get("cancel"):
            db.interrupt()
        else:
            requests.put(r)
    # The IDE closed the connection.
    db.interrupt()
    requests.put(None)


out = open(sys.stdout.fileno(), "w", encoding="utf-8", newline="\n", closefd=False)
# What a program in between prints must not get into the answers.
sys.stdout = sys.stderr
try:
    import duckdb
except ImportError:
    answer({"missing": True})
    sys.exit(0)
except Exception as e:
    answer({"error": "duckdb does not load: " + str(e)})
    sys.exit(0)
try:
    db = duckdb.connect(sys.argv[1], read_only=len(sys.argv) > 2)
except Exception as e:
    answer({"error": str(e)})
    sys.exit(0)
answer({"version": duckdb.__version__})
requests = queue.Queue()
threading.Thread(target=read, args=(requests,), daemon=True).start()
while True:
    r = requests.get()
    if r is None:
        break
    try:
        answer(execute(r))
    except KeyboardInterrupt:
        break
    except BaseException as e:
        answer({"error": str(e) or type(e).__name__})
try:
    db.close()
except Exception:
    pass
