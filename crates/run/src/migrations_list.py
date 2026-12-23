# Lists the migrations of Alembic (argument: alembic.ini) or Django (run by `manage.py shell`)
# as one line of JSON after a mark: env.py and settings may print things of their own.
import json, os, sys

MARK = "\x02litebrisk-migrations:"


def alembic(ini):
    from alembic.config import Config
    from alembic.runtime.environment import EnvironmentContext
    from alembic.script import ScriptDirectory

    config = Config(ini)
    script = ScriptDirectory.from_config(config)
    heads = set(script.get_heads())
    found = []
    for r in script.walk_revisions():
        down = r.down_revision
        parents = [] if down is None else [down] if isinstance(down, str) else list(down)
        found.append({"id": r.revision, "group": "", "name": r.doc or "", "parents": parents, "file": r.path, "head": r.revision in heads})
    current, error = [], None

    def take(rev, context):
        current.extend(context.get_current_heads())
        return []

    try:
        with EnvironmentContext(config, script, fn=take, dont_mutate=True):
            script.run_env()
    except Exception as e:
        error = f"{type(e).__name__}: {e}"
    return {"migrations": found, "current": current, "error": error}


def django():
    from django.db import connection
    from django.db.migrations.loader import MigrationLoader

    error, applied = None, []
    try:
        loader = MigrationLoader(connection, ignore_no_initial=True)
        applied = [f"{a}.{n}" for a, n in loader.applied_migrations]
    except Exception as e:
        error = f"{type(e).__name__}: {e}"
        loader = MigrationLoader(None, ignore_no_initial=True)
    leaves = set(loader.graph.leaf_nodes())
    order = []
    for leaf in sorted(leaves):
        order.extend(k for k in loader.graph.forwards_plan(leaf) if k not in order)
    found = []
    for key in reversed(order):
        m = loader.graph.nodes[key]
        if m is None:
            continue
        parents = [f"{p.key[0]}.{p.key[1]}" for p in sorted(loader.graph.node_map[key].parents)]
        file = getattr(sys.modules.get(type(m).__module__), "__file__", None)
        found.append({"id": f"{key[0]}.{key[1]}", "group": key[0], "name": key[1], "parents": parents, "file": file, "head": key in leaves})
    return {"migrations": found, "current": applied, "error": error}


ini = os.environ.pop("LITEBRISK_ALEMBIC_INI", None)
print("\n" + MARK + json.dumps(alembic(ini) if ini else django()))
