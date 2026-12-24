"""Runs the deployment checks of a Django project: `manage.py check --deploy` and
`makemigrations --check`. Reads {"manage", "settings"}, writes what each one said."""

import json
import os
import subprocess
import sys

job = json.load(sys.stdin)
env = {**os.environ, "PYTHONUTF8": "1", "PYTHONDONTWRITEBYTECODE": "1", "NO_COLOR": "1"}


def manage(*args):
    done = subprocess.run([sys.executable, job["manage"], *args], env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", stdin=subprocess.DEVNULL)
    return {"code": done.returncode, "out": done.stdout, "err": done.stderr}


settings = ["--settings", job["settings"]] if job["settings"] else []
json.dump({"check": manage("check", "--deploy", *settings), "migrations": manage("makemigrations", "--check", "--dry-run", "--noinput")}, sys.stdout)
