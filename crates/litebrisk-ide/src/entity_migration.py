"""What `manage.py makemigrations` would write for one app, as text: nothing is written and no
database is asked. Reads {"manage", "settings", "app"}, writes {"files": [[path, text]]} or
{"error"}."""

import contextlib
import json
import os
import sys

job = json.load(sys.stdin)
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(job["manage"]))
os.environ.setdefault("DJANGO_SETTINGS_MODULE", job["settings"])


def migrations(name):
    import django
    from django.apps import apps
    from django.db.migrations.autodetector import MigrationAutodetector
    from django.db.migrations.loader import MigrationLoader
    from django.db.migrations.questioner import NonInteractiveMigrationQuestioner
    from django.db.migrations.state import ProjectState
    from django.db.migrations.writer import MigrationWriter

    django.setup()
    # The app by its folder: its label may be another.
    found = [c for c in apps.get_app_configs() if os.path.basename(c.path) == name]
    if not found:
        raise LookupError(f"{name} is not in INSTALLED_APPS")
    label = found[0].label
    loader = MigrationLoader(None, ignore_no_migrations=True)
    if len(loader.graph.leaf_nodes(label)) > 1:
        raise LookupError(f"the migrations of {label} have several heads: merge them first")
    asks = NonInteractiveMigrationQuestioner(specified_apps={label}, dry_run=True, verbosity=0, log=lambda said: print(said, file=sys.stderr))
    detector = MigrationAutodetector(loader.project_state(), ProjectState.from_apps(apps), asks)
    changes = detector.changes(graph=loader.graph, trim_to_apps={label}, convert_apps={label})
    writers = [MigrationWriter(m, include_header=False) for m in changes.get(label, [])]
    return [[w.path, w.as_string()] for w in writers]


# What the project prints while it loads is not the answer.
with contextlib.redirect_stdout(sys.stderr):
    try:
        answer = {"files": migrations(job["app"])}
    except (Exception, SystemExit) as e:
        said = str(e) if not isinstance(e, SystemExit) else "a new field needs a default for the rows that are there"
        answer = {"error": said or type(e).__name__}
json.dump(answer, sys.stdout)
