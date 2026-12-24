"""Litebrisk IDE test runner plugin: reports pytest progress as JSON lines to $LITEBRISK_IDE_TEST_EVENTS.

Loaded through PYTEST_PLUGINS, so the command line stays a plain `python -m pytest ...`.
Only reporting hooks are used; collection and execution are pytest's own.
"""
import copy
import json
import linecache
import os
import random
import sysconfig
import time

try:
    from pytest import hookimpl
except ImportError:  # The unittest runner takes `error_info` from here; pytest may be missing.
    def hookimpl(**_):
        return lambda f: f

_out = None
_reports = {}
_errors = {}
_library = None
_session = None
# What every fixture took: {(name, where it is defined): numbers}. `_making` holds the ones being
# made now, so that a fixture asked for by another one is not counted twice.
_fixtures = {}
_making = []


def _number(name):
    try:
        return int(os.environ.get(name, ""))
    except ValueError:
        return None


# "Run Repeatedly": how often every chosen test runs, and whether the first failure ends it.
_repeat = _number("LITEBRISK_IDE_TESTS_REPEAT") or 1
_until_failure = os.environ.get("LITEBRISK_IDE_TESTS_UNTIL_FAILURE") == "1"
# "Random Order": the seed the order is made from.
_seed = _number("LITEBRISK_IDE_TESTS_SEED")
# Many repeated tests at once would fill the test tree.
_MAX_ITEMS = 5000


def _emit(**ev):
    global _out
    if _out is None:
        path = os.environ.get("LITEBRISK_IDE_TEST_EVENTS")
        if not path:
            return
        _out = open(path, "a", encoding="utf-8")
    _out.write(json.dumps(ev, ensure_ascii=False) + "\n")
    _out.flush()


def _is_library(path):
    global _library
    if _library is None:
        found = [sysconfig.get_path(k) for k in ("stdlib", "platstdlib", "purelib", "platlib")]
        _library = tuple(os.path.normcase(os.path.abspath(p)) + os.sep for p in found if p)
    return os.path.normcase(path).startswith(_library) or os.path.dirname(path) == os.path.dirname(os.path.abspath(__file__))


def error_info(kind, exc, tb):
    """What failed a test and where, for the editor: the exception and the frames outside of
    Python's own and installed packages, outermost first, each with the source line that ran."""
    frames = []
    library = None
    while tb is not None:
        code = tb.tb_frame.f_code
        library = code.co_filename
        if not code.co_filename.startswith("<"):
            path = os.path.abspath(code.co_filename)
            if not _is_library(path):
                text = linecache.getline(path, tb.tb_lineno, tb.tb_frame.f_globals).strip()
                frames.append({"file": path, "line": tb.tb_lineno, "name": code.co_name, "code": text[:500]})
                library = None
        tb = tb.tb_next
    # Endless recursion: its start and its end say enough.
    if len(frames) > 60:
        frames = frames[:20] + frames[-40:]
    try:
        message = str(exc)
    except Exception:
        message = ""
    return {"type": getattr(kind, "__name__", str(kind)), "message": message[:20000], "frames": frames, "library": library}


def _file_of(item):
    p = getattr(item, "path", None) or getattr(item, "fspath", None)
    return str(p) if p is not None else ""


def _coverage():
    """The running coverage measurement, when the IDE asked for the lines of every test."""
    if os.environ.get("LITEBRISK_IDE_TEST_CONTEXTS") != "1":
        return None
    try:
        import coverage

        return coverage.Coverage.current()
    except Exception:
        return None


def pytest_report_header(config):
    if _seed is not None:
        return "random order, seed %d" % _seed


def pytest_sessionstart(session):
    global _session
    _session = session
    root = getattr(session.config, "rootpath", None) or session.config.rootdir
    _emit(event="session", rootdir=str(root))


def pytest_collection_finish(session):
    tests = []
    for item in session.items:
        if _until_failure and getattr(item, "_litebrisk_run", 1) > 1:
            # How many runs it takes is not known yet.
            continue
        line = None
        try:
            if item.location[1] is not None:
                line = item.location[1] + 1
        except Exception:
            pass
        tests.append({"id": item.nodeid, "file": _file_of(item), "line": line})
    _emit(event="collected", tests=tests)


def _again(item, run):
    """The same test as another item: `test_x[run 2]`."""
    new = copy.copy(item)
    new._nodeid = "%s[run %d]" % (item.nodeid, run)
    new._litebrisk_run = run
    new._report_sections = []
    new.user_properties = list(item.user_properties)
    # A test method gets an object of its class of its own.
    if new.__dict__.get("_instance") is not None:
        del new.__dict__["_instance"]
        new.__dict__.pop("_obj", None)
    if hasattr(new, "_initrequest"):
        new._initrequest()
    return new


def _shuffled(items, seed):
    """Modules, the classes in them and the tests in those change places; what belongs
    together stays together, so shared fixtures are not made again for every test."""
    rng = random.Random(seed)
    weights = {}

    def key(item):
        out, at = [], ""
        for part in item.nodeid.split("::"):
            at += "::" + part
            if at not in weights:
                weights[at] = rng.random()
            out.append(weights[at])
        return out

    return sorted(items, key=key)


def pytest_collection_modifyitems(session, config, items):
    if _seed is not None:
        items[:] = _shuffled(items, _seed)
    if _repeat > 1 and items:
        rounds = max(2, min(_repeat, _MAX_ITEMS // len(items)))
        once = list(items)
        items[:] = [_again(item, n) for n in range(1, rounds + 1) for item in once]
    # "Rerun Failed Tests First": the IDE lists the last run's failures in this file.
    path = os.environ.get("LITEBRISK_IDE_TESTS_FIRST")
    if not path:
        return
    try:
        with open(path, encoding="utf-8") as f:
            first = set(l for l in f.read().split("\n") if l)
    except OSError:
        return
    items[:] = [i for i in items if i.nodeid in first] + [i for i in items if i.nodeid not in first]


def _fixture_place(fixturedef):
    try:
        code = getattr(fixturedef.func, "__wrapped__", fixturedef.func).__code__
        return os.path.abspath(code.co_filename), code.co_firstlineno
    except Exception:
        return "", None


def _fixture_timer(fixturedef, request):
    """The numbers of a fixture, and the place it is made for: a test, a class, a module."""
    key = (fixturedef.argname, getattr(fixturedef, "baseid", "") or "")
    f = _fixtures.get(key)
    if f is None:
        file, line = _fixture_place(fixturedef)
        f = _fixtures[key] = {
            "name": fixturedef.argname,
            "scope": str(fixturedef.scope),
            "file": file,
            "line": line,
            "library": not file or _is_library(file),
            "uses": [str(a) for a in fixturedef.argnames if a != "request"],
            "count": 0,
            "setup": 0.0,
            "teardown": 0.0,
            "slowest": 0.0,
            "modules": set(),
            "params": set(),
        }
    return f


@hookimpl(hookwrapper=True)
def pytest_fixture_setup(fixturedef, request):
    inner = [0.0]
    _making.append(inner)
    began = time.perf_counter()
    yield
    took = time.perf_counter() - began
    _making.pop()
    if _making:
        _making[-1][0] += took
    try:
        f = _fixture_timer(fixturedef, request)
        own = max(0.0, took - inner[0])
        f["count"] += 1
        f["setup"] += own
        f["slowest"] = max(f["slowest"], own)
        f["modules"].add(request.node.nodeid.split("::")[0])
        f["params"].add(getattr(request, "param_index", 0))
        # The finalizers run from the last one: those of the fixtures that use this one, then
        # this mark, then its own.
        fixturedef.addfinalizer(lambda: setattr(fixturedef, "_litebrisk_teardown", time.perf_counter()))
    except Exception:
        # The numbers are an extra: the tests go on without them.
        pass


def pytest_fixture_post_finalizer(fixturedef, request):
    began = getattr(fixturedef, "_litebrisk_teardown", None)
    if began is None:
        return
    fixturedef._litebrisk_teardown = None
    f = _fixtures.get((fixturedef.argname, getattr(fixturedef, "baseid", "") or ""))
    if f is not None:
        f["teardown"] += time.perf_counter() - began


@hookimpl(hookwrapper=True)
def pytest_make_collect_report(collector):
    began = time.perf_counter()
    yield
    # A module is imported when its tests are looked for.
    if type(collector).__name__ == "Module":
        _emit(event="module", id=collector.nodeid, file=_file_of(collector), seconds=time.perf_counter() - began)


def pytest_collectreport(report):
    if report.failed:
        _emit(event="collecterror", id=report.nodeid, message=report.longreprtext)


@hookimpl(hookwrapper=True)
def pytest_runtest_makereport(item, call):
    # Around the others: for unittest classes pytest itself puts the exception into `call` here.
    yield
    # A failed teardown keeps the test's own error.
    if call.excinfo is not None and call.excinfo.typename != "Skipped":
        _errors.setdefault(item.nodeid, error_info(call.excinfo.type, call.excinfo.value, call.excinfo.tb))


def pytest_runtest_logstart(nodeid, location):
    _reports[nodeid] = []
    _errors.pop(nodeid, None)
    _emit(event="start", id=nodeid)
    cov = _coverage()
    if cov is not None:
        try:
            cov.switch_context(nodeid)
        except Exception:
            # Without contexts the coverage itself is still right.
            pass


def pytest_runtest_logreport(report):
    _reports.setdefault(report.nodeid, []).append(report)


def pytest_runtest_logfinish(nodeid, location):
    reps = _reports.pop(nodeid, [])
    outcome = "passed"
    message = []
    duration = 0.0
    phases = {"setup": 0.0, "call": 0.0, "teardown": 0.0}
    for r in reps:
        took = getattr(r, "duration", 0.0) or 0.0
        duration += took
        if r.when in phases:
            phases[r.when] += took
        if r.failed:
            if r.when == "call":
                outcome = "failed"
            elif outcome != "failed":
                outcome = "error"
            message.append(r.longreprtext)
        elif r.skipped:
            if outcome == "passed":
                outcome = "skipped"
            if hasattr(r, "wasxfail"):
                message.append("XFAIL " + (r.wasxfail or ""))
            elif isinstance(r.longrepr, tuple) and len(r.longrepr) == 3:
                message.append(str(r.longrepr[2]))
            else:
                message.append(r.longreprtext)
    # Each phase report repeats the captures of the earlier phases: take the last one.
    output = ""
    if reps:
        output = "".join("----- %s -----\n%s\n" % (name, text) for name, text in reps[-1].sections if text)
    error = _errors.pop(nodeid, None)
    if outcome not in ("failed", "error"):
        error = None
    _emit(event="finish", id=nodeid, outcome=outcome, duration=duration, message="\n".join(m for m in message if m), output=output, error=error,
          phases=[phases["setup"], phases["call"], phases["teardown"]])
    if _until_failure and outcome in ("failed", "error") and _session is not None:
        _session.shouldfail = "a repeated test failed"


def pytest_sessionfinish(session, exitstatus):
    if _fixtures:
        _emit(event="fixtures", fixtures=[dict(f, modules=len(f["modules"]), params=len(f["params"])) for f in _fixtures.values()])
    _emit(event="done", exitstatus=int(exitstatus))
