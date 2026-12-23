# Part of the hook: prints values from lines of the program's files without a change in them, for
# "Print Until the Program Ends". `sys.monitoring` tells of the start of each function once, and
# of a line only where something is printed, so the rest of the program runs at its own speed.
import json
import os
import sys

NAME = "Litebrisk IDE"


def full(path):
    return os.path.normcase(os.path.abspath(path))


def pieces(message):
    """[(text, None) or (expression, its code)]: as debugpy reads a log message."""
    out, text, i = [], "", 0
    while i < len(message):
        if message[i] != "{":
            text += message[i]
            i += 1
            continue
        depth, j = 1, i + 1
        while j < len(message) and depth:
            depth += {"{": 1, "}": -1}.get(message[j], 0)
            j += 1
        inside = message[i + 1 : j - 1] if not depth else ""
        try:
            code = compile("(" + inside + "\n)", "<print>", "eval") if inside.strip() else None
        except SyntaxError as e:
            code = "raise SyntaxError(%r)" % e.msg
        if code is None:
            text += message[i:j]
        else:
            out += [(text, None), (inside, code)]
            text = ""
        i = j
    return out + [(text, None)]


def start(wanted):
    lines = {}  # by file: {line: [pieces]}
    for w in wanted:
        lines.setdefault(full(w["path"]), {}).setdefault(w["line"], []).append(pieces(w["message"]))
    monitoring, files = sys.monitoring, {}
    for tool in (4, 3, 5):
        try:
            monitoring.use_tool_id(tool, NAME)
            break
        except ValueError:
            pass
    else:
        return "other tools in the program, such as a profiler, take all places for it"
    E = monitoring.events

    def of(code):
        file = code.co_filename
        if file not in files:
            files[file] = lines.get(full(file))
        return files[file]

    def on_start(code, offset):
        here = of(code)
        if here and any(line in here for _, _, line in code.co_lines()):
            monitoring.set_local_events(tool, code, E.LINE)
        return monitoring.DISABLE

    def on_line(code, line):
        messages = of(code).get(line)
        if not messages:
            return monitoring.DISABLE
        frame = sys._getframe(1)
        for m in messages:
            text = ""
            for piece, expression in m:
                if expression is None:
                    text += piece
                    continue
                try:
                    if type(expression) is str:
                        exec(expression)
                    text += str(eval(expression, frame.f_globals, frame.f_locals))
                except Exception as e:
                    text += "<%s: %s>" % (type(e).__name__, e)
            out = sys.stderr or sys.__stderr__
            if out is not None:
                out.write("%s:%d  %s\n" % (os.path.basename(code.co_filename), line, text))
                out.flush()

    monitoring.register_callback(tool, E.PY_START, on_start)
    monitoring.register_callback(tool, E.LINE, on_line)
    monitoring.set_events(tool, E.PY_START)
    return None


def install():
    why = "Python 3.12 or newer is needed; Debug prints them in every version"
    if sys.version_info >= (3, 12):
        with open(os.environ["LITEBRISK_IDE_PRINTS"], encoding="utf-8") as f:
            why = start(json.load(f))
    if why and sys.stderr is not None:
        sys.stderr.write("Litebrisk IDE cannot print the temporary values: %s\n" % why)
        os.environ["LITEBRISK_IDE_PRINTS"] = ""  # said once, not by each child process


install()
