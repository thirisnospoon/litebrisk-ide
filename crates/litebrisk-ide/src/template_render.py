# Renders one Django or Jinja template with sample data, in a process of its own. Standard
# input: {"engine": "django" | "jinja", "path", "text", "name", "folders", "settings",
# "data"}. Standard output: one JSON object: {"html", "files", "missing", "notes"} or {"error",
# "line", "file"} or {"no_engine": true}. Every HTML element of the answer has the attribute
# `data-litebrisk-at=F:L`: the template it is written in, by its number in "files", and the
# line there. What the project's code prints goes to standard error.
import json
import os
import re
import sys
import traceback

MAX_HTML = 5000000
missing = []
notes = []
files = []

NEXT = re.compile(r"<!--|</?[a-zA-Z][\w:.-]*|\{[%{#]")
IN_TAG = re.compile(r"[\"'>]|\{[%{#]")
END = {"{%": "%}", "{{": "}}", "{#": "#}", "<!--": "-->"}
RAW_BLOCK = re.compile(r"\{%[-+]?\s*(raw|verbatim|comment)\b")
RAW_TAGS = ("script", "style", "textarea", "title")


def mark(text, path):
    """The template with each element's place as an attribute; the lines stay as they are."""
    if path not in files:
        files.append(path)
    number = files.index(path)
    out = []
    done = at = 0
    line, counted = 1, 0

    def after(end, start):
        i = text.find(end, start)
        return len(text) if i < 0 else i + len(end)

    while True:
        m = NEXT.search(text, at)
        if not m:
            break
        token = m.group()
        if token in END:
            raw = RAW_BLOCK.match(text, m.start())
            at = after(END[token], m.end())
            if raw:
                close = re.compile(r"\{%[-+]?\s*end" + raw.group(1) + r"\b.*?%\}", re.S).search(text, at)
                at = close.end() if close else len(text)
            continue
        at = m.end()
        # `<h{{ level }}>`: the name goes on.
        if token[1] != "/" and at < len(text) and text[at] in " \t\r\n>/":
            line += text.count("\n", counted, m.start())
            counted = m.start()
            out.append(text[done:at] + " data-litebrisk-at=%d:%d" % (number, line))
            # `<br/>`: the slash is not a part of the value.
            if text[at] == "/":
                out.append(" ")
            done = at
        # To the end of the tag, over the values and the template's own tags in it.
        while True:
            m = IN_TAG.search(text, at)
            if not m:
                at = len(text)
                break
            at = m.end()
            if m.group() == ">":
                break
            if m.group() in END:
                at = after(END[m.group()], at)
            else:
                quote = m.group()
                while at < len(text) and text[at] != quote:
                    if text[at : at + 2] in END:
                        at = after(END[text[at : at + 2]], at + 2)
                    else:
                        at += 1
                at += 1
        name = token[1:].lower()
        if name in RAW_TAGS:
            close = re.compile("</" + name, re.I).search(text, at)
            at = close.start() if close else len(text)
    out.append(text[done:])
    return "".join(out)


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

    html = not re.search(r"\.(txt|md|cfg|conf|ini|toml|ya?ml|json|sql|sh|py|xml)(\.(j2|jinja2?))?$", q["name"])
    marked = mark if html else lambda text, path: text

    def load(name):
        if name == q["name"]:
            return marked(q["text"], q["path"]), q["path"], lambda: True
        parts = [p for p in name.split("/") if p]
        if ".." in parts:
            return None
        for folder in q["folders"]:
            path = os.path.join(folder, *parts)
            if os.path.isfile(path):
                with open(path, encoding="utf-8") as f:
                    return marked(f.read(), path), path, lambda: True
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
    from django.template.loaders import app_directories, filesystem, locmem

    marked = mark if re.search(r"\.html?$", q["name"]) else lambda text, path: text

    class Files(filesystem.Loader):
        def get_contents(self, origin):
            return marked(super().get_contents(origin), str(origin.name))

    class Apps(app_directories.Loader):
        def get_contents(self, origin):
            return marked(super().get_contents(origin), str(origin.name))

    folders = list(base.dirs if base else []) + q["folders"]
    engine = Engine(
        dirs=folders,
        debug=True,
        loaders=[],
        string_if_invalid=Invalid("%s"),
        libraries=dict(base.libraries) if base else {},
        builtins=[b for b in base.builtins if b not in Engine.default_builtins] if base else [],
    )

    own = locmem.Loader(engine, {q["name"]: marked(q["text"], q["path"])})
    # Set where the engine keeps those it makes from names.
    engine.template_loaders = [own, Files(engine, [str(f) for f in folders])] + ([Apps(engine)] if base else [])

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
    answer["files"] = files
    answer["missing"] = missing
    answer["notes"] = notes
    out.write(json.dumps(answer).encode("utf-8"))
    out.flush()


main()
