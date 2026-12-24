# What a FastAPI, Starlette, Django or Flask server does with each request, told to the IDE
# that started it over a connection to 127.0.0.1. Loaded by boot.py into a server process.
#
# Rules: the program never waits for the IDE and never sees an error of this file; what it
# passes and gets is what it would without it.
import _socket
import _thread
import contextvars
import functools
import os
import sys
import time

MAX_BODY = 64 << 10
MAX_QUEUE = 200
MAX_SQL = 300
MAX_SQL_TEXT = 4000
MAX_PROBLEMS = 50
MAX_VALUE = 200
TICKET_SECONDS = 60
HEADER = "x-litebrisk-sign-in"

current = contextvars.ContextVar("litebrisk_request", default=None)
state = {"kind": ""}


def quiet(f):
    """An error in here is nobody's business but ours."""

    @functools.wraps(f)
    def run(*args, **kwargs):
        try:
            return f(*args, **kwargs)
        except Exception:
            return None

    return run


# --- The connection -------------------------------------------------------------------------


class Link:
    def __init__(self):
        # The real ones, whatever a library puts in their place later.
        self.start = _thread.start_new_thread
        self.lock = _thread.allocate_lock()
        self.reset()

    def reset(self):
        """Also in a forked child: the threads and the connection stayed with the parent."""
        self.lock = _thread.allocate_lock()
        self.wake = _thread.allocate_lock()
        self.wake.acquire()
        self.queue = []
        self.dropped = 0
        self.running = False
        self.dead = False

    def send(self, item):
        if self.dead:
            return
        with self.lock:
            if len(self.queue) >= MAX_QUEUE:
                self.dropped += 1
                return
            self.queue.append(item)
            first, self.running = not self.running, True
        if first:
            self.start(self.write, ())
        try:
            self.wake.release()
        except RuntimeError:  # awake already
            pass

    def write(self):
        import json

        try:
            port, token, proof = os.environ["LITEBRISK_IDE_REQUESTS"].split(":")
            sock = _socket.socket(_socket.AF_INET, _socket.SOCK_STREAM)
            sock.settimeout(5)
            sock.connect(("127.0.0.1", int(port)))
            hello = {"token": token, "pid": os.getpid(), "kind": state["kind"]}
            sock.sendall((json.dumps(hello) + "\n").encode())
            # Another program may have the port by now: only the IDE knows the second half.
            answer = b""
            while len(answer) <= len(proof):
                data = sock.recv(len(proof) + 1 - len(answer))
                if not data:
                    break
                answer += data
            if answer != proof.encode() + b"\n":
                raise ConnectionError
            sock.settimeout(None)
            self.start(self.read, (sock,))
            while True:
                self.wake.acquire()
                with self.lock:
                    items, self.queue = self.queue, []
                    dropped, self.dropped = self.dropped, 0
                for item in items:
                    if dropped:
                        item["dropped"], dropped = dropped, 0
                    # A lone surrogate is as good as any other text for JSON.
                    sock.sendall((json.dumps(item, default=str) + "\n").encode("utf-8", "replace"))
        except Exception:
            self.dead = True
            self.queue = []

    def read(self, sock):
        import json

        rest = b""
        try:
            while True:
                data = sock.recv(65536)
                if not data:
                    break
                rest += data
                while b"\n" in rest:
                    line, _, rest = rest.partition(b"\n")
                    asked = json.loads(line)
                    try:
                        answer = answer_to(asked)
                    except Exception as e:
                        answer = {"why": "error", "error": "%s: %s" % (type(e).__name__, e)}
                    answer["reply"] = asked.get("id")
                    self.send(answer)
        except Exception:
            pass
        self.dead = True


link = Link()
if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=link.reset)


@quiet
def found(kind):
    """A framework is in the process: the IDE can ask it from now on."""
    state["kind"] = kind
    link.send({"kind": kind})


# --- Places in the code ---------------------------------------------------------------------


def _folder(path):
    return os.path.join(os.path.normcase(os.path.abspath(path)), "")


ROOT = _folder(os.environ.get("LITEBRISK_IDE_REQUESTS_ROOT") or os.getcwd())
VENV = _folder(sys.prefix) if sys.prefix != sys.base_prefix else None
known = {}


def ours(name):
    """Is the file the user's own?"""
    is_ours = known.get(name)
    if is_ours is None:
        path = os.path.normcase(os.path.abspath(name))
        is_ours = not name.startswith("<") and path.startswith(ROOT) and "site-packages" not in path and "dist-packages" not in path
        is_ours = is_ours and not (VENV and VENV != ROOT and path.startswith(VENV))
        known[name] = is_ours
    return is_ours


def caller():
    """The innermost line of the user's code that is being run: (file, line)."""
    frame = sys._getframe(1)
    inner = None
    for _ in range(8):
        while frame is not None:
            if ours(frame.f_code.co_filename):
                return os.path.abspath(frame.f_code.co_filename), frame.f_lineno
            frame = frame.f_back
        # SQLAlchemy's asyncio runs its synchronous part in a greenlet: the code that awaits
        # it is in the parent.
        greenlet = sys.modules.get("greenlet")
        if greenlet is None:
            break
        inner = (inner or greenlet.getcurrent()).parent
        if inner is None:
            break
        frame = inner.gr_frame
    return "", 0


def unwrapped(f):
    for _ in range(50):
        inner = getattr(f, "__wrapped__", None) or (f.func if isinstance(f, functools.partial) else None)
        if inner is None:
            break
        f = inner
    return f


def place(f):
    """A function, a class or a callable object as the IDE opens it."""
    f = unwrapped(f)
    code = getattr(getattr(f, "__func__", f), "__code__", None)
    if code is not None:
        return {"name": getattr(f, "__qualname__", code.co_name), "file": os.path.abspath(code.co_filename), "line": code.co_firstlineno}
    cls = f if isinstance(f, type) else type(f)
    module = sys.modules.get(cls.__module__)
    file = getattr(module, "__file__", None)
    return {"name": cls.__qualname__, "file": os.path.abspath(file) if file else "", "line": 0}


# --- One request ----------------------------------------------------------------------------


class Record:
    def __init__(self, method, path, headers, scheme, server, client):
        self.at = time.time()
        self.start = self.mark = time.perf_counter()
        self.method = method
        self.path = path
        self.scheme = scheme
        self.server = server
        self.client = client
        ticket = None
        self.headers = []
        for k, v in headers:
            if k.lower() == HEADER:
                ticket = v
            else:
                self.headers.append((k, v))
        self.status = None
        self.error = None
        self.body = bytearray()
        self.body_ended = False
        self.sql = {}
        self.sql_left = 0
        self.steps = []
        self.chain = None
        self.passes = 0
        self.solving = []
        self.solved = set()
        self.handler = None
        self.route = None
        self.dependant = None
        self.problems = []
        self.user = self.redeem(ticket) if ticket else None
        self.signed_in = False
        self.refused = None
        self.done = False

    def redeem(self, ticket):
        """The user a request of the IDE is sent as: see `new_ticket`."""
        from urllib.parse import unquote_to_bytes

        for t in ticket.split(","):
            asked = tickets.pop(t.strip(), None)
            if asked is None or asked["until"] < time.monotonic():
                continue
            forwarded = any(k.lower() in ("forwarded", "x-forwarded-for", "x-real-ip") for k, _ in self.headers)
            same = asked["method"] == self.method and unquote_to_bytes(asked["path"]) == unquote_to_bytes(self.path)
            if same and not forwarded and is_loopback(self.client):
                return asked["user"]
        return None

    def took_body(self, data, ended):
        room = MAX_BODY + 1 - len(self.body)
        if room > 0:
            self.body += data[:room]
        self.body_ended = self.body_ended or ended

    def step(self, kind, info, ms, **more):
        self.steps.append(dict(info, kind=kind, ms=ms, **more))

    def passed(self, info):
        """A middleware has let the request through."""
        now = time.perf_counter()
        self.step("middleware", info, (now - self.mark) * 1000)
        self.passes += 1
        self.mark = now

    def finish(self):
        if self.done:
            return
        self.done = True
        ms = (time.perf_counter() - self.start) * 1000
        try:
            if self.chain and self.passes < len(self.chain) and self.handler is None:
                self.step("middleware", self.chain[self.passes], (time.perf_counter() - self.mark) * 1000, answered=True)
            length = next((v for k, v in self.headers if k.lower() == "content-length"), "0")
            whole = len(self.body) <= MAX_BODY and (self.body_ended or not length.isdigit() or len(self.body) >= int(length))
            link.send(
                {
                    "ev": "request",
                    "at": int(self.at * 1000),
                    "pid": os.getpid(),
                    "ms": ms,
                    "method": self.method,
                    "path": self.path,
                    "scheme": self.scheme,
                    "server": self.server,
                    "headers": self.headers,
                    "body": self.body[:MAX_BODY].hex(),
                    "whole": whole,
                    "status": self.status,
                    "error": self.error,
                    "handler": self.handler and place(self.handler),
                    "route": self.route,
                    "steps": self.steps,
                    "sql": [[f, n, text, c, t] for (f, n, text), (c, t) in self.sql.items()],
                    "sql_left": self.sql_left,
                    "problems": self.problems[:MAX_PROBLEMS],
                    "user": self.user,
                    "signed_in": self.signed_in,
                    "refused": self.refused,
                }
            )
        except Exception:
            pass


def is_loopback(address):
    return address in ("127.0.0.1", "::1", "::ffff:127.0.0.1")


def active():
    record = current.get()
    return None if record is None or record.done else record


# --- ASGI and WSGI --------------------------------------------------------------------------


@quiet
def of_scope(scope):
    raw = scope.get("raw_path")
    path = raw.decode("latin-1") if raw else scope.get("path", "/")
    query = scope.get("query_string") or b""
    if query and "?" not in path:
        path += "?" + query.decode("latin-1")
    headers = [(k.decode("latin-1"), v.decode("latin-1")) for k, v in scope.get("headers") or ()]
    client = (scope.get("client") or ("",))[0]
    record = Record(scope.get("method", ""), path, headers, scope.get("scheme", "http"), list(scope.get("server") or ()), client)
    if len(record.headers) != len(headers):
        scope["headers"] = [h for h in scope["headers"] if h[0].lower() != HEADER.encode()]
    return record


@quiet
def take_route(record, scope):
    """Starlette's router leaves in the scope what the request got to."""
    if record.handler is None:
        record.handler = scope.get("endpoint")
    if record.route is None:
        record.route = getattr(scope.get("route"), "path", None)


def asgi(original, prepare=None):
    @functools.wraps(original)
    async def __call__(self, scope, receive, send):
        record = None
        if scope.get("type") == "http" and active() is None:
            record = of_scope(scope)
        if record is None:
            return await original(self, scope, receive, send)
        if prepare:
            prepare(self, record)

        async def receiving():
            message = await receive()
            if message.get("type") == "http.request":
                record.took_body(message.get("body") or b"", not message.get("more_body"))
            return message

        async def sending(message):
            if message.get("type") == "http.response.start":
                record.status = message.get("status")
                if record.status == 500 and sys.exc_info()[0] is not None:
                    # The answer is sent from where the exception was caught.
                    record.error = sys.exc_info()[0].__name__
                take_route(record, scope)
            await send(message)
            if message.get("type") == "http.response.body" and not message.get("more_body"):
                record.finish()

        token = current.set(record)
        try:
            return await original(self, scope, receiving, sending)
        except BaseException as e:
            record.error = type(e).__name__
            raise
        finally:
            record.finish()
            try:
                current.reset(token)
            except ValueError:
                pass

    return __call__


class Input:
    """`wsgi.input` that remembers what was read of it."""

    def __init__(self, real, record):
        self._real = real
        self._record = record

    def __getattr__(self, name):
        return getattr(self._real, name)

    def _took(self, data):
        self._record.took_body(data, False)
        return data

    def read(self, *args):
        return self._took(self._real.read(*args))

    def readline(self, *args):
        return self._took(self._real.readline(*args))

    def readinto(self, buffer):
        n = self._real.readinto(buffer)
        if n:
            self._took(bytes(memoryview(buffer)[:n]))
        return n

    def readlines(self, *args):
        lines = self._real.readlines(*args)
        self._took(b"".join(lines))
        return lines

    def __iter__(self):
        for line in self._real:
            yield self._took(line)


@quiet
def of_environ(environ):
    from urllib.parse import quote

    # The path as it came, else built again from its decoded parts.
    path = environ.get("REQUEST_URI") or environ.get("RAW_URI")
    if not path or not path.startswith("/"):
        path = quote((environ.get("SCRIPT_NAME", "") + environ.get("PATH_INFO", "")).encode("latin-1", "replace"), safe="/;=,:@!$&'()*+~") or "/"
        if environ.get("QUERY_STRING"):
            path += "?" + environ["QUERY_STRING"]
    headers = [(k[5:].replace("_", "-").title(), str(v)) for k, v in environ.items() if k.startswith("HTTP_")]
    for k, name in (("CONTENT_TYPE", "Content-Type"), ("CONTENT_LENGTH", "Content-Length")):
        if environ.get(k):
            headers.append((name, str(environ[k])))
    server = [environ.get("SERVER_NAME", ""), int(environ.get("SERVER_PORT") or 0)]
    record = Record(environ.get("REQUEST_METHOD", ""), path, headers, environ.get("wsgi.url_scheme", "http"), server, environ.get("REMOTE_ADDR", ""))
    environ.pop("HTTP_" + HEADER.upper().replace("-", "_"), None)
    if environ.get("wsgi.input") is not None and (environ.get("CONTENT_LENGTH") or environ.get("HTTP_TRANSFER_ENCODING")):
        environ["wsgi.input"] = Input(environ["wsgi.input"], record)
    return record


def wsgi(original, prepare=None):
    @functools.wraps(original)
    def __call__(self, environ, start_response):
        record = of_environ(environ) if active() is None else None
        if record is None:
            return original(self, environ, start_response)
        if prepare:
            prepare(self, record)

        def starting(status, headers, *args):
            record.status = int(status[:3])
            return start_response(status, headers, *args)

        token = current.set(record)
        try:
            return original(self, environ, starting)
        except BaseException as e:
            record.error = type(e).__name__
            raise
        finally:
            record.finish()
            current.reset(token)

    return __call__


# --- Starlette and FastAPI ------------------------------------------------------------------

chains = None  # the middleware of each application


class Step:
    """The application a middleware was given: a call says that the middleware is done with
    the request on its way in."""

    __slots__ = ("app", "_info")

    def __init__(self, app, info):
        self.app = app
        self._info = info

    async def __call__(self, scope, receive, send):
        record = active() if scope.get("type") == "http" else None
        if record is not None:
            record.passed(self._info)
        await self.app(scope, receive, send)

    def __getattr__(self, name):
        return getattr(self.app, name)


def build_middleware_stack(original):
    import copy
    import weakref

    global chains
    if chains is None:
        chains = weakref.WeakKeyDictionary()

    def told(middleware, chain):
        cls = middleware.cls
        function = (getattr(middleware, "kwargs", None) or {}).get("dispatch")
        info = place(function or cls)

        def make(app, *args, **kwargs):
            return cls(Step(app, info), *args, **kwargs)

        mine = copy.copy(middleware)
        mine.cls = make
        chain.append(info)
        return mine

    @functools.wraps(original)
    def build(self):
        kept = self.user_middleware
        chain = []
        try:
            mine = [told(m, chain) for m in kept]
        except Exception:
            return original(self)
        self.user_middleware = mine
        try:
            app = original(self)
        finally:
            self.user_middleware = kept
        chains[self] = chain
        record = active()
        if record is not None:
            record.chain, record.mark = chain, time.perf_counter()
        return app

    return build


@quiet
def of_application(app, record):
    record.chain = chains.get(app) if chains is not None else None


def patch_starlette(module):
    cls = module.Starlette
    cls.build_middleware_stack = build_middleware_stack(cls.build_middleware_stack)
    cls.__call__ = asgi(cls.__call__, of_application)
    found("starlette")


def patch_fastapi(module):
    cls = module.FastAPI
    if "build_middleware_stack" in cls.__dict__:
        cls.build_middleware_stack = build_middleware_stack(cls.build_middleware_stack)
    found("fastapi")


def patch_dependencies(module):
    original = module.solve_dependencies

    @functools.wraps(original)
    async def solve_dependencies(*args, **kwargs):
        record, dependant = active(), kwargs.get("dependant")
        if record is None or dependant is None:
            return await original(*args, **kwargs)
        entering(record, dependant)
        try:
            result = await original(*args, **kwargs)
        except BaseException:
            leaving(record, dependant, None, True)
            raise
        leaving(record, dependant, result, False)
        return result

    # A dependency is called by the one it is for, between the solving of its own
    # dependencies and that of the next one: this is where its time is read.
    @quiet
    def entering(record, dependant):
        if record.solving:
            ended(record, False)
        else:
            record.dependant = dependant
            record.handler = dependant.call
        record.solving.append(None)

    @quiet
    def ended(record, failed):
        called = record.solving[-1]
        record.solving[-1] = None
        if called is not None:
            call, since = called
            more = {"answered": True} if failed else {}
            record.step("dependency", place(call), (time.perf_counter() - since) * 1000, depth=len(record.solving) - 1, **more)

    @quiet
    def leaving(record, dependant, result, failed):
        ended(record, failed)
        record.solving.pop()
        if failed or not record.solving:
            return
        errors = result[1] if isinstance(result, tuple) else getattr(result, "errors", None)
        key = id(dependant.call)
        if errors or (getattr(dependant, "use_cache", True) and key in record.solved):
            return
        record.solved.add(key)
        record.solving[-1] = (dependant.call, time.perf_counter())

    parameters = module.request_params_to_args

    @functools.wraps(parameters)
    def request_params_to_args(*args, **kwargs):
        # The first thing after the last dependency: its time does not have this in it.
        record = active()
        if record is not None and record.solving:
            ended(record, False)
        return parameters(*args, **kwargs)

    module.solve_dependencies = solve_dependencies
    module.request_params_to_args = request_params_to_args


def patch_fastapi_errors(module):
    cls = module.RequestValidationError
    original = cls.__init__

    @functools.wraps(original)
    def __init__(self, errors, *args, **kwargs):
        original(self, errors, *args, **kwargs)
        take(errors)

    @quiet
    def take(errors):
        record = active()
        if record is None:
            return
        for e in list(errors)[:MAX_PROBLEMS]:
            if not isinstance(e, dict):  # pydantic 1 through an old FastAPI
                continue
            loc = list(e.get("loc") or ())
            kind = str(e.get("type", ""))
            told = {"in": str(loc[0]) if loc else "", "field": [x if isinstance(x, int) else str(x) for x in loc[1:]], "type": kind, "msg": str(e.get("msg", ""))}
            if "input" in e and not kind.endswith("missing"):
                told["got"] = value(e["input"])
            told["ctx"] = {str(k): value(v) for k, v in (e.get("ctx") or {}).items()}
            told["model"] = field_place(record.dependant, loc)
            record.problems.append(told)

    cls.__init__ = __init__


def value(v):
    """A value as Python writes it, cut."""
    if isinstance(v, BaseException):
        text = str(v)
    elif isinstance(v, (str, bytes)):
        text = repr(v[:MAX_VALUE])
    elif isinstance(v, (int, float, bool, type(None))) or not isinstance(v, (dict, list, tuple, set)):
        text = str(v) if v is None or isinstance(v, (int, float, bool)) else type(v).__name__
    elif len(v) > 50:
        text = "%s, %d" % (type(v).__name__, len(v))
    else:
        text = repr(v)
    return text if len(text) <= MAX_VALUE else text[:MAX_VALUE] + "\u2026"


@quiet
def field_place(dependant, loc):
    """The class and the field a pydantic error is about, or the function whose parameter it is."""
    if dependant is None or len(loc) < 2:
        return None
    where = {"body": "body_params", "query": "query_params", "path": "path_params", "header": "header_params", "cookie": "cookie_params"}.get(loc[0])
    owners = [dependant]
    for d in owners:  # grows: those of the dependencies too
        if len(owners) < 200:
            owners.extend(d.dependencies)
    params = [(d, p) for d in owners for p in getattr(d, where, ())]
    for d, p in params:
        if loc[1] in (p.name, getattr(p, "alias", p.name)):
            return model_field(annotation(p), loc[2:]) or dict(place(d.call), field=p.name)
    for d, p in params:
        inside = model_field(annotation(p), loc[1:])
        if inside:
            return inside
    return None


def annotation(field):
    info = getattr(field, "field_info", field)
    return getattr(info, "annotation", None) or getattr(field, "outer_type_", None) or getattr(field, "type_", None)


def classes(tp, depth=0):
    """The pydantic classes in a type: `list[Item] | None` has Item."""
    import typing

    if isinstance(tp, type) and (hasattr(tp, "model_fields") or hasattr(tp, "__fields__")):
        yield tp
    elif depth < 6:
        for a in typing.get_args(tp):
            for c in classes(a, depth + 1):
                yield c


def model_field(tp, path):
    best = None
    for name in path:
        if isinstance(name, int):
            continue
        for cls in classes(tp):
            fields = getattr(cls, "model_fields", None) or getattr(cls, "__fields__", None) or {}
            for own, f in fields.items():
                if name in (own, getattr(f, "alias", None), getattr(f, "validation_alias", None)):
                    best = dict(place(defining(cls, own)), field=own)
                    tp = annotation(f)
                    break
            else:
                continue
            break
    return best


def defining(cls, field):
    for c in cls.__mro__:
        names = c.__dict__.get("__annotations__")
        if names is None and sys.version_info >= (3, 14):
            try:
                names = c.__annotations__
            except Exception:  # a name that is not known yet
                names = None
        if field in (names or ()) or field in c.__dict__:
            return c
    return cls


# --- Flask ----------------------------------------------------------------------------------


def patch_flask(module):
    cls = module.Flask
    cls.__call__ = wsgi(cls.__call__)
    preprocess, ensure = cls.preprocess_request, cls.ensure_sync

    @quiet
    def take(self, record):
        from flask import request

        record.route = request.url_rule and request.url_rule.rule
        view = self.view_functions.get(request.endpoint)
        cls = getattr(view, "view_class", None)
        record.handler = method_of(cls, record.method) if cls else view

    @functools.wraps(preprocess)
    def preprocess_request(self, *args, **kwargs):
        record = active()
        if record is None:
            return preprocess(self, *args, **kwargs)
        record.before = True
        try:
            answer = preprocess(self, *args, **kwargs)
        finally:
            record.before = False
        if answer is None:
            take(self, record)
        elif record.steps:
            record.steps[-1]["answered"] = True
        return answer

    @functools.wraps(ensure)
    def ensure_sync(self, func):
        run = ensure(self, func)
        record = active()
        if record is None or not getattr(record, "before", False):
            return run

        def timed(*args, **kwargs):
            since = time.perf_counter()
            try:
                return run(*args, **kwargs)
            finally:
                record.step("before_request", place(func), (time.perf_counter() - since) * 1000)

        return timed

    cls.preprocess_request = preprocess_request
    cls.ensure_sync = ensure_sync
    found("flask")


def method_of(cls, method):
    own = getattr(cls, method.lower(), None)
    return own if own is not None and hasattr(own, "__code__") and ours(own.__code__.co_filename) else cls


def patch_flask_login(module):
    import weakref

    cls = module.LoginManager
    original, init_app = cls._load_user, cls.init_app
    state["flask_apps"] = weakref.WeakSet()

    @functools.wraps(init_app)
    def of_app(self, app, *args, **kwargs):
        state["flask_apps"].add(app)
        return init_app(self, app, *args, **kwargs)

    @functools.wraps(original)
    def _load_user(self, *args, **kwargs):
        record = active()
        user = None
        if record is not None and record.user is not None:
            user = flask_user(self, record)
        if user is None:
            return original(self, *args, **kwargs)
        record.signed_in = True
        return self._update_request_context_with_user(user)

    cls._load_user, cls.init_app = _load_user, of_app


@quiet
def flask_user(manager, record):
    from flask import current_app

    if not current_app.debug:
        record.refused = "debug"
        return None
    record.refused = "user"
    user = manager._user_callback(record.user) if manager._user_callback else None
    if user is not None:
        record.refused = None
    return user


# --- Django ---------------------------------------------------------------------------------


def patch_django_base(module):
    cls = module.BaseHandler
    load, resolve = cls.load_middleware, cls.resolve_request
    is_async = getattr(module, "iscoroutinefunction", None)
    if is_async is None:
        import asyncio

        is_async = asyncio.iscoroutinefunction

    def told(middleware, chain):
        info = place(middleware)

        def make(get_response):
            # Told by the middleware's own call of what comes after it.
            if is_async(get_response):

                async def after(request):
                    record = active()
                    if record is not None:
                        record.passed(info)
                    return await get_response(request)

            else:

                def after(request):
                    record = active()
                    if record is not None:
                        record.passed(info)
                    return get_response(request)

            mine = middleware(functools.update_wrapper(after, get_response))
            if mine is not None:
                chain.append(info)
            return mine

        functools.update_wrapper(make, middleware, updated=())
        for name in ("sync_capable", "async_capable"):
            if hasattr(middleware, name):
                setattr(make, name, getattr(middleware, name))
        return make

    @functools.wraps(load)
    def load_middleware(self, *args, **kwargs):
        chain, real = [], module.import_string
        module.import_string = lambda path: told(real(path), chain)
        try:
            load(self, *args, **kwargs)
        finally:
            module.import_string = real
        chain.reverse()
        self._litebrisk_chain = chain

    @functools.wraps(resolve)
    def resolve_request(self, request, *args, **kwargs):
        match = resolve(self, request, *args, **kwargs)
        record = active()
        if record is not None:
            take(record, match)
        return match

    @quiet
    def take(record, match):
        view = unwrapped(match.func)
        view = match.func if getattr(match.func, "view_class", None) or getattr(match.func, "cls", None) else view
        cls = getattr(view, "view_class", None) or getattr(view, "cls", None)
        method = (getattr(view, "actions", None) or {}).get(record.method.lower(), record.method)
        record.handler = method_of(cls, method) if cls else view
        record.route = getattr(match, "route", None)

    if hasattr(module, "import_string"):
        cls.load_middleware = load_middleware
    cls.resolve_request = resolve_request


@quiet
def of_django(handler, record):
    record.chain = getattr(handler, "_litebrisk_chain", None)


def patch_django_wsgi(module):
    module.WSGIHandler.__call__ = wsgi(module.WSGIHandler.__call__, of_django)
    found("django")


def patch_django_asgi(module):
    module.ASGIHandler.__call__ = asgi(module.ASGIHandler.__call__, of_django)
    found("django")


def patch_django_auth(module):
    cls = module.AuthenticationMiddleware
    original = cls.process_request

    @functools.wraps(original)
    def process_request(self, request):
        answer = original(self, request)
        record = active()
        if record is not None and record.user is not None:
            sign_in(request, record)
        return answer

    @quiet
    def sign_in(request, record):
        from django.conf import settings
        from django.contrib.auth import get_user_model

        if settings.DEBUG is not True:
            record.refused = "debug"
            return
        record.refused = "user"
        user = get_user_model()._default_manager.get(pk=record.user)
        request.user = request._cached_user = user
        if hasattr(request, "auser"):

            async def auser():
                return user

            request.auser = auser
        # What the test clients of Django and of REST framework do.
        request._dont_enforce_csrf_checks = True
        request._force_auth_user = user
        record.signed_in, record.refused = True, None

    cls.process_request = process_request


def patch_django_db(module):
    cls = module.CursorWrapper

    def timed(original):
        @functools.wraps(original)
        def run(self, sql, *args, **kwargs):
            record = active()
            if record is None:
                return original(self, sql, *args, **kwargs)
            since = time.perf_counter()
            try:
                return original(self, sql, *args, **kwargs)
            finally:
                took_sql(record, sql, since)

        return run

    cls.execute = timed(cls.execute)
    cls.executemany = timed(cls.executemany)


def patch_django_forms(module):
    cls = module.BaseForm
    original = cls.full_clean

    @functools.wraps(original)
    def full_clean(self, *args, **kwargs):
        original(self, *args, **kwargs)
        record = active()
        if record is not None and self._errors:
            take(self, record)

    @quiet
    def take(form, record):
        declared = getattr(form, "declared_fields", None) or {}
        model = getattr(getattr(form, "_meta", None), "model", None)
        for field, errors in form._errors.as_data().items():
            for e in errors:
                told = {"in": "form", "field": [] if field == "__all__" else [field], "type": str(e.code or ""), "msg": "; ".join(e.messages)}
                told["ctx"] = {str(k): value(v) for k, v in (e.params or {}).items()}
                if field != "__all__" and form.is_bound:
                    got = form.data.get(form.add_prefix(field))
                    if got is not None and e.code != "required":
                        told["got"] = value(got)
                owner = type(form) if field == "__all__" or field in declared or model is None else model
                told["model"] = dict(place(defining(owner, field)), field=field)
                record.problems.append(told)

    cls.full_clean = full_clean


def patch_rest_framework(module):
    def told(cls):
        original = cls.is_valid

        @functools.wraps(original)
        def is_valid(self, *args, **kwargs):
            try:
                return original(self, *args, **kwargs)
            finally:
                record = active()
                if record is not None and self.parent is None and getattr(self, "_errors", None):
                    take(self, record)

        cls.is_valid = is_valid

    @quiet
    def take(serializer, record):
        def walk(errors, data, path):
            if isinstance(errors, dict):
                for k, v in errors.items():
                    walk(v, data.get(k, missing) if hasattr(data, "get") else missing, path + [k])
            elif isinstance(errors, (list, tuple)):
                for i, v in enumerate(errors):
                    if isinstance(v, (dict, list, tuple)):
                        walk(v, data[i] if isinstance(data, (list, tuple)) and i < len(data) else missing, path + [i])
                    elif len(record.problems) < MAX_PROBLEMS:
                        add(v, data, path)

        def add(e, data, path):
            told = {"in": "body", "field": [p for p in path if p != "non_field_errors"], "type": str(getattr(e, "code", "")), "msg": str(e), "ctx": {}}
            if data is not missing and told["type"] != "required":
                told["got"] = value(data)
            told["model"] = owner(serializer, told["field"])
            record.problems.append(told)

        missing = object()
        walk(serializer._errors, getattr(serializer, "initial_data", missing), [])

    @quiet
    def owner(serializer, path):
        at, best = serializer, dict(place(type(serializer)), field="")
        for name in path:
            if isinstance(name, int):
                at = getattr(at, "child", at)
                continue
            at = getattr(at, "child", at)
            cls = type(at)
            model = getattr(getattr(cls, "Meta", None), "model", None)
            declared = getattr(cls, "_declared_fields", None) or {}
            best = dict(place(cls if name in declared or model is None else defining(model, name)), field=name)
            at = (getattr(at, "fields", None) or {}).get(name)
        return best

    told(module.BaseSerializer)
    if "is_valid" in module.ListSerializer.__dict__:
        told(module.ListSerializer)


# --- SQL ------------------------------------------------------------------------------------


@quiet
def took_sql(record, sql, since):
    ms = (time.perf_counter() - since) * 1000
    file, line = caller()
    key = (file, line, str(sql)[:MAX_SQL_TEXT])
    entry = record.sql.get(key)
    if entry is not None:
        entry[0] += 1
        entry[1] += ms
    elif len(record.sql) < MAX_SQL:
        record.sql[key] = [1, ms]
    else:
        record.sql_left += 1


def patch_sqlalchemy(module):
    from sqlalchemy import event
    from sqlalchemy.engine import Engine

    # One level: a statement does not run inside another one's execution on a context.
    def before(conn, cursor, statement, parameters, context, executemany):
        if active() is not None and context is not None:
            context._litebrisk_since = time.perf_counter()

    def after(conn, cursor, statement, parameters, context, executemany):
        record, since = active(), getattr(context, "_litebrisk_since", None)
        if record is not None and since is not None:
            took_sql(record, statement, since)

    event.listen(Engine, "before_cursor_execute", before)
    event.listen(Engine, "after_cursor_execute", after)


# --- What the IDE asks ----------------------------------------------------------------------

# A request the IDE is about to send as a user carries a ticket: made here, good once, for one
# method and path, from this computer, and only while the server is in its debug mode.
tickets = {}


def answer_to(asked):
    kind = state["kind"]
    if kind == "django":
        from django.apps import apps
        from django.conf import settings

        if settings.DEBUG is not True:
            return {"why": "debug"}
        if not apps.is_installed("django.contrib.auth"):
            return {"why": "auth"}
    elif kind == "flask":
        if not state.get("flask_apps"):
            return {"why": "auth"}
        if not any(app.debug for app in list(state["flask_apps"])):
            return {"why": "debug"}
    else:
        return {"why": "framework"}
    if asked["do"] == "users":
        return {"users": django_users(asked.get("like") or "")} if kind == "django" else {"by_id": True}
    return new_ticket(asked)


def new_ticket(asked):
    import secrets

    now = time.monotonic()
    for t in [t for t, a in list(tickets.items()) if a["until"] < now]:
        tickets.pop(t, None)
    ticket = secrets.token_urlsafe(32)
    tickets[ticket] = {"user": str(asked["user"]), "method": asked["method"], "path": asked["path"], "until": now + TICKET_SECONDS}
    return {"ticket": ticket}


def django_users(like):
    from django.contrib.auth import get_user_model
    from django.db import connections

    try:
        model = get_user_model()
        users = model._default_manager.order_by("pk")
        if like:
            users = users.filter(**{model.USERNAME_FIELD + "__icontains": like})
        return [[str(u.pk), str(u.get_username()), bool(getattr(u, "is_superuser", False)), bool(getattr(u, "is_staff", False))] for u in users[:100]]
    finally:
        # Those of this thread.
        connections.close_all()


PATCHES = {
    "starlette.applications": patch_starlette,
    "fastapi.applications": patch_fastapi,
    "fastapi.dependencies.utils": patch_dependencies,
    "fastapi.exceptions": patch_fastapi_errors,
    "flask.app": patch_flask,
    "flask_login.login_manager": patch_flask_login,
    "django.core.handlers.base": patch_django_base,
    "django.core.handlers.wsgi": patch_django_wsgi,
    "django.core.handlers.asgi": patch_django_asgi,
    "django.contrib.auth.middleware": patch_django_auth,
    "django.db.backends.utils": patch_django_db,
    "django.forms.forms": patch_django_forms,
    "rest_framework.serializers": patch_rest_framework,
    "sqlalchemy": patch_sqlalchemy,
}
