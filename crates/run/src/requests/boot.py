# On the path of the servers Litebrisk IDE runs, as their sitecustomize: the Requests list. It
# waits for a web framework to be imported and only then loads watch.py, which stands next to
# it. A sitecustomize of the user's own still runs.


def _install():
    import os
    import sys

    if not os.environ.get("LITEBRISK_IDE_REQUESTS") or sys.version_info < (3, 8):
        return
    folder = os.path.dirname(os.path.abspath(__file__))
    wanted = frozenset(
        (
            "starlette.applications",
            "fastapi.applications",
            "fastapi.dependencies.utils",
            "fastapi.exceptions",
            "flask.app",
            "flask_login.login_manager",
            "django.core.handlers.base",
            "django.core.handlers.wsgi",
            "django.core.handlers.asgi",
            "django.contrib.auth.middleware",
            "django.db.backends.utils",
            "django.forms.forms",
            "rest_framework.serializers",
            "sqlalchemy",
        )
    )
    watch = {}

    def patch(name, module):
        if not watch:
            with open(os.path.join(folder, "watch.py"), encoding="utf-8") as f:
                source = f.read()
            # Not a path: a debugger that stays in the user's code does not step in here.
            exec(compile(source, "<litebrisk-ide>", "exec"), watch)
        watch["PATCHES"][name](module)

    class Loader:
        """Runs the module as its own loader does, then has it patched."""

        def __init__(self, real, name):
            self._real = real
            self._name = name

        def __getattr__(self, name):
            return getattr(self._real, name)

        def create_module(self, spec):
            return self._real.create_module(spec)

        def exec_module(self, module):
            module.__loader__ = module.__spec__.loader = self._real
            self._real.exec_module(module)
            try:
                patch(self._name, module)
            except Exception:
                pass

    class Finder:
        def find_spec(self, name, path=None, target=None):
            if name not in wanted:
                return None
            for finder in list(sys.meta_path):
                find = None if finder is self else getattr(finder, "find_spec", None)
                spec = find(name, path, target) if find else None
                if spec is not None:
                    if hasattr(spec.loader, "exec_module") and hasattr(spec.loader, "create_module"):
                        spec.loader = Loader(spec.loader, name)
                    return spec
            return None

    sys.meta_path.insert(0, Finder())


def _next():
    """The sitecustomize this one stands before."""
    import sys

    here = __file__.replace("\\", "/").rpartition("/")[0]
    sys.path[:] = [p for p in sys.path if p.replace("\\", "/") != here]
    mine = sys.modules.pop("sitecustomize", None)
    try:
        import sitecustomize  # noqa: F401
    except ImportError as e:
        if getattr(e, "name", None) not in (None, "sitecustomize"):
            raise
        sys.modules["sitecustomize"] = mine


try:
    _install()
except Exception:
    pass
_next()
