# Runs in the Python Console, in a notebook's kernel and inside the debugged program: a chain of
# calls on a table step by step. Each step runs once, on the value of the step before.


class _LitebriskWhole(str):
    """A text that the console and the kernel pass on uncut."""

    __litebrisk_whole__ = True


def _litebrisk_chain(steps, ns, every):
    """`steps`: [code, names] each; a name that is a function of the user stops the run unless
    `every`. Returns the JSON of what each step gave."""
    import json
    import sys
    import time

    pd = sys.modules.get("pandas")
    np = sys.modules.get("numpy")
    ROWS = 200
    COLUMNS = 200
    own = "_litebrisk_value"

    def cell(v):
        s = v if isinstance(v, str) else str(v)
        s = s if len(s) <= 300 else s[:300] + "…"
        if any(c in s for c in '\t\n\r"'):
            s = '"' + s.replace('"', '""') + '"'
        return s

    def table(o):
        index = [str(x) if x is not None else "(index)" for x in o.index.names]
        many = len(index) > 1
        sub = o.iloc[:ROWS, :COLUMNS]
        lines = ["\t".join(cell(c) for c in index + [str(c) for c in sub.columns])]
        for i, r in zip(sub.index, sub.itertuples(index=False, name=None)):
            lines.append("\t".join(cell(v) for v in (list(i) if many else [i]) + list(r)))
        return "\n".join(lines) + "\n"

    def show(o):
        out = {"kind": type(o).__name__}
        if pd is not None and isinstance(o, pd.DataFrame):
            out.update(rows=len(o), cols=len(o.columns), text=table(o))
        elif pd is not None and isinstance(o, pd.Series):
            out.update(rows=len(o), cols=1, text=table(o.to_frame()))
        elif np is not None and isinstance(o, np.ndarray) and o.ndim in (1, 2):
            a = o.reshape(-1, 1) if o.ndim == 1 else o
            head = ["(index)"] + [str(i) for i in range(min(a.shape[1], COLUMNS))]
            rows = [[i] + list(r[:COLUMNS]) for i, r in enumerate(a[:ROWS])]
            out.update(rows=int(a.shape[0]), cols=int(a.shape[1]), text="\n".join("\t".join(cell(v) for v in r) for r in [head] + rows) + "\n")
        elif pd is not None and type(o).__name__ in ("DataFrameGroupBy", "SeriesGroupBy"):
            sizes = o.size()
            if isinstance(sizes, pd.Series):
                sizes = sizes.to_frame("rows")
            out.update(groups=len(sizes), text=table(sizes))
        else:
            s = repr(o)
            out["value"] = s[:5000] + ("…" if len(s) > 5000 else "")
        return out

    def function(name):
        """Whether `name` is a function that is not one of Python, pandas or numpy."""
        try:
            v = eval(name, ns)
        except Exception:
            return False
        if not callable(v):
            return False
        home = (getattr(v, "__module__", None) or "builtins").split(".")[0]
        return home not in ("builtins", "pandas", "numpy", "math", "operator", "statistics", "datetime", "decimal")

    ns = dict(ns)
    done = []
    try:
        for i, (code, names) in enumerate(steps):
            stop = None if every else next((n for n in names if function(n)), None)
            if stop:
                done.append({"calls": stop})
                break
            whole = "(" + (own if i else "") + code + "\n)"
            started = time.perf_counter()
            value = eval(compile(whole, "<step %d>" % (i + 1), "eval", dont_inherit=True), ns)
            took = time.perf_counter() - started
            ns[own] = value
            out = show(value)
            out["ms"] = took * 1000
            done.append(out)
    except KeyboardInterrupt:
        done.append({"error": "KeyboardInterrupt"})
    except Exception as e:
        done.append({"error": ("%s: %s" % (type(e).__name__, e))[:5000]})
    return _LitebriskWhole(json.dumps(done).encode().hex())
