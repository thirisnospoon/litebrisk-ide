# Runs inside the debugged program for comparing tables: rows a..b of a DataFrame, a Series or an
# array, whole, as tab-separated text (the labels first), as hex of JSON.


def _litebrisk_rows(o, a, b):
    import json
    import sys

    pd = sys.modules.get("pandas")
    np = sys.modules.get("numpy")

    def cell(v):
        s = v if isinstance(v, str) else str(v)
        if any(c in s for c in '\t\n\r"'):
            s = '"' + s.replace('"', '""') + '"'
        return s

    try:
        if pd is not None and isinstance(o, pd.Series):
            o = o.to_frame()
        if pd is not None and isinstance(o, pd.DataFrame):
            n = len(o)
            names = [str(x) if x is not None else "(index)" for x in o.index.names]
            head = names + [str(c) for c in o.columns]
            many = len(names) > 1
            sub = o.iloc[a:b]
            rows = [(list(i) if many else [i]) + list(r) for i, r in zip(sub.index, sub.itertuples(index=False, name=None))]
        elif np is not None and isinstance(o, np.ndarray):
            arr = o.reshape(1, 1) if o.ndim == 0 else o.reshape(o.shape[0], -1)
            n = arr.shape[0]
            head = ["(index)"] + [str(i) for i in range(arr.shape[1])]
            rows = [[i] + list(arr[i]) for i in range(a, min(b, n))]
        else:
            raise TypeError("not a DataFrame, a Series or an array: " + type(o).__name__)
        lines = ["\t".join(cell(c) for c in head)] if a == 0 else []
        lines += ["\t".join(cell(v) for v in r) for r in rows]
        return json.dumps({"total": int(n), "text": "\n".join(lines) + "\n"}).encode().hex()
    except Exception as e:
        return json.dumps({"error": "%s: %s" % (type(e).__name__, e)}).encode().hex()
