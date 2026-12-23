# Reads the first rows of a Parquet file with whichever of pyarrow, polars and pandas the
# project's Python has. Standard input: {"path": ..., "rows": N}. Standard output: a line of
# JSON ({"engine", "total", "columns"} or {"missing": true}), then the rows separated by tabs,
# the names of the columns first.
import json
import sys


def text(v):
    if v is None:
        return ""
    if isinstance(v, (bytes, bytearray, memoryview)):
        b = bytes(v[:200])
        s = "0x" + b.hex() + ("..." if len(v) > 200 else "")
    else:
        s = str(v)
    if len(s) > 32000:
        s = s[:32000] + "..."
    s = s.replace("\r\n", "\n").replace("\r", "\n")
    if any(c in s for c in '\t\n"'):
        s = '"' + s.replace('"', '""') + '"'
    return s


def with_pyarrow(path, limit):
    import pyarrow.parquet as pq

    f = pq.ParquetFile(path)

    def rows():
        left = limit
        for batch in f.iter_batches(batch_size=min(limit, 10000)):
            columns = [c.to_pylist() for c in batch.columns]
            for row in zip(*columns):
                if left == 0:
                    return
                left -= 1
                yield row

    return f.metadata.num_rows, list(f.schema_arrow.names), rows()


def with_polars(path, limit):
    import polars as pl

    lazy = pl.scan_parquet(path)
    total = lazy.select(pl.len()).collect().item()
    frame = lazy.head(limit).collect()
    return total, frame.columns, frame.iter_rows()


def with_pandas(path, limit):
    import pandas as pd

    # It has no engine of its own: this fails with ImportError when none is there.
    frame = pd.read_parquet(path)
    head = frame.head(limit)
    head = head.astype(object).where(head.notna(), None)
    return len(frame), [str(c) for c in frame.columns], head.itertuples(index=False, name=None)


def main():
    q = json.load(sys.stdin)
    out = sys.stdout.buffer
    for name, read in (("pyarrow", with_pyarrow), ("polars", with_polars), ("pandas", with_pandas)):
        try:
            total, columns, rows = read(q["path"], q["rows"])
        except ImportError:
            continue
        head = {"engine": name, "total": total, "columns": len(columns)}
        out.write((json.dumps(head) + "\n").encode())
        out.write(("\t".join(text(c) or '""' for c in columns) + "\n").encode("utf-8", "replace"))
        for row in rows:
            out.write((("\t".join(text(v) for v in row)) or '""').encode("utf-8", "replace") + b"\n")
        return
    out.write(b'{"missing": true}\n')


main()
