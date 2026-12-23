"""One evaluation for the regular expression panel: a request as JSON on stdin, the answer as
JSON on stdout. The empty line before it says that Python has started, so that the time limit
counts only the matching."""

import json
import re
import sys
import warnings

MAX_MATCHES = 1000


def main():
    q = json.loads(sys.stdin.buffer.read())
    sys.stdout.write("\n")
    sys.stdout.flush()
    pattern, text = q["pattern"], q["text"]
    try:
        if q["bytes"]:
            pattern, text = pattern.encode("latin-1"), text.encode("utf-8")
        flags = 0
        for f in q["flags"]:
            flags |= getattr(re, f)
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            rx = re.compile(pattern, flags)
    except re.error as e:
        return {"error": e.msg, "at": e.pos}
    except (ValueError, OverflowError, RecursionError) as e:
        return {"error": str(e), "at": None}

    def chars(i):
        return len(text[:i].decode("utf-8", "replace")) if q["bytes"] and i >= 0 else i

    if q["whole"] is None:
        found = rx.finditer(text)
    else:
        found = filter(None, [getattr(rx, q["whole"])(text)])
    matches, more = [], False
    for m in found:
        if len(matches) == MAX_MATCHES:
            more = True
            break
        matches.append([[chars(i) for i in m.span(g)] for g in range(rx.groups + 1)])
    names = [None] * (rx.groups + 1)
    for name, i in rx.groupindex.items():
        names[i] = name
    return {"names": names, "matches": matches, "more": more}


json.dump(main(), sys.stdout)
