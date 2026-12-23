# Renders one Django or Jinja template with sample data, in a process of its own. Standard
# input: {"engine": "django" | "jinja", "path", "text", "name", "folders", "settings",
# "data"}. Standard output: one JSON object: {"html", "missing", "notes"} or {"error",
# "line", "file"} or {"no_engine": true}. What the project's code prints goes to standard error.
import json
import os
import re
import sys
import traceback

MAX_HTML = 5000000
missing = []
notes = []


def lacks(name):
    if name and name not in missing and len(missing) < 200:
        missing.append(name)


def note(text):
    if text not in notes and len(notes) < 20:
        notes.append(text)


def jinja(q):
    try:
        import jinja2
        import jinja2.ext
    except ImportError:
        return {"no_engine": True}

    class Sample(jinja2.ChainableUndefined):
        """A value the data does not have: empty, and remembered."""

        __slots__ = ()

        def _seen(self):
            lacks(self._undefined_name)

        def __getattr__(self, name):
            if name[:2] == "__":
                raise AttributeError(name)
            return sub(self, name)

        def __getitem__(self, key):
            return sub(self, key)

        def __call__(self, *args, **kwargs):
            self._seen()
            return ""

        def __str__(self):
            self._seen()
            return ""

        def __html__(self):
            return str(self)

        def __iter__(self):
            self._seen()
            return iter(())

        def __len__(self):
            self._seen()
            return 0

        def __bool__(self):
            self._seen()
            return False

    def sub(owner, key):
        return Sample(name="%s.%s" % (owner._undefined_name, key))

    class Lenient(dict):
        """Filters and tests of the application itself are not here: the value goes through."""

        def __init__(self, known, kind, otherwise):
            super().__init__(known)
            self.kind, self.otherwise = kind, otherwise

        def __contains__(self, name):
            return True

        def get(self, name, default=None):
            return self[name]

        def __missing__(self, name):
            note("%s:%s" % (self.kind, name))
            return self.otherwise

    def load(name):
        if name == q["name"]:
            return q["text"], q["path"], lambda: True
        parts = [p for p in name.split("/") if p]
        if ".." in parts:
            return None
        for folder in q["folders"]:
            path = os.path.join(folder, *parts)
            if os.path.isfile(path):
                with open(path, encoding="utf-8") as f:
                    return f.read(), path, lambda: True
        return None

    env = jinja2.Environment(
        loader=jinja2.FunctionLoader(load),
        undefined=Sample,
        autoescape=not re.search(r"\.(txt|md|cfg|conf|ini|toml|ya?ml|json|sql|sh|py)(\.(j2|jinja2?))?$", q["name"]),
        extensions=["jinja2.ext.i18n", "jinja2.ext.do", "jinja2.ext.loopcontrols"],
    )
    env.install_null_translations(newstyle=True)
    env.filters = Lenient(env.filters, "filter", lambda value, *a, **k: value)
    env.tests = Lenient(env.tests, "test", lambda value, *a, **k: False)

    def url(*args, **kwargs):
        note("url")
        return "#"

    env.globals.update(url_for=url, static=url, url=url, get_flashed_messages=lambda *a, **k: [], csrf_token=lambda: "")
    try:
        return {"html": env.get_template(q["name"]).render(q["data"])}
    except jinja2.TemplateSyntaxError as e:
        return {"error": e.message, "line": e.lineno, "file": e.filename or q["path"]}
    except jinja2.TemplateNotFound as e:
        found = place(q, sys.exc_info()[2])
        return dict(found, error="Template not found: %s" % e)
    except Exception as e:
        return dict(place(q, sys.exc_info()[2]), error="%s: %s" % (type(e).__name__, e))


def place(q, tb):
    """The last line of a template that a traceback of Jinja goes through."""
    files = [os.path.normcase(q["path"])] + [os.path.normcase(f) for f in q["folders"]]
    for f in reversed(traceback.extract_tb(tb)):
        name = os.path.normcase(f.filename)
        if name == files[0] or any(name.startswith(d + os.sep) for d in files[1:]):
            return {"line": f.lineno, "file": f.filename}
    return {}


def django(q):
    try:
        import django
        from django.conf import settings
        from django.template import Context
        from django.template.engine import Engine
    except ImportError:
        return {"no_engine": True}

    class Invalid(str):
        """What Django writes for a value the data does not have: nothing, and remembered."""

        def __mod__(self, var):
            lacks(str(var))
            return ""

    base = None
    try:
        if q["settings"]:
            os.environ.setdefault("DJANGO_SETTINGS_MODULE", q["settings"])
        django.setup()
        base = Engine.get_default()
    except (Exception, SystemExit) as e:
        note("setup:%s: %s" % (type(e).__name__, e))
        from django.utils.functional import empty

        settings._wrapped = empty
        settings.configure()
    own = {q["name"]: q["text"]}
    folders = list(base.dirs if base else []) + q["folders"]
    loaders = [("django.template.loaders.locmem.Loader", own), ("django.template.loaders.filesystem.Loader", folders)]
    if base:
        loaders.append("django.template.loaders.app_directories.Loader")
    engine = Engine(
        dirs=folders,
        debug=True,
        loaders=loaders,
        string_if_invalid=Invalid("%s"),
        libraries=dict(base.libraries) if base else {},
        builtins=[b for b in base.builtins if b not in Engine.default_builtins] if base else [],
    )

    def lenient(node):
        real = node.render

        def render(self, context):
            try:
                return real(self, context)
            except Exception:
                note("url")
                return "#"

        node.render = render

    from django.template.defaulttags import URLNode
    from django.templatetags.static import StaticNode

    lenient(URLNode)
    lenient(StaticNode)
    try:
        return {"html": engine.get_template(q["name"]).render(Context(dict(q["data"], csrf_token="sample")))}
    except Exception as e:
        found = getattr(e, "template_debug", None) or {}
        name = found.get("name")
        file = q["path"] if not name or name == q["name"] else name
        text = str(e) if type(e).__name__ == "TemplateSyntaxError" else "%s: %s" % (type(e).__name__, e)
        return {"error": text, "line": found.get("line"), "file": file}


def main():
    q = json.loads(sys.stdin.buffer.read().decode("utf-8"))
    out = sys.stdout.buffer
    sys.stdout = sys.stderr
    # `-c` leaves the current folder first on the path: the project's modules are found there.
    answer = (django if q["engine"] == "django" else jinja)(q)
    if len(answer.get("html", "")) > MAX_HTML:
        answer = {"error": "The page is too large to show"}
    answer["missing"] = missing
    answer["notes"] = notes
    out.write(json.dumps(answer).encode("utf-8"))
    out.flush()


main()
