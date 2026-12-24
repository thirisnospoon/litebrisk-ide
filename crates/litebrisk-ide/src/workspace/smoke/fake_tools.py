"""Fills the virtual environment of a smoke with stand-ins, and makes a package index.

`fake_tools.py <project>`: PyInstaller, build and twine as small modules that do what the
smoke looks at and nothing else, an installed `demo-lib` 1.0, and `../index` with demo-lib
2.0 and an archive with a wrong checksum. Nothing is downloaded and nothing leaves the folder.
"""

import hashlib
import json
import os
import pathlib
import sys
import zipfile

root = pathlib.Path(sys.argv[1])
site = next(p for p in (root / ".venv").rglob("site-packages") if p.is_dir())

PYINSTALLER = r'''
import argparse, io, os, sys, zipfile
p = argparse.ArgumentParser()
for flag in ("--noconfirm", "--clean", "--onefile", "--onedir", "--windowed", "--console"):
    p.add_argument(flag, action="store_true")
p.add_argument("--name"); p.add_argument("--icon")
p.add_argument("--add-data", action="append", default=[])
p.add_argument("--hidden-import", action="append", default=[])
p.add_argument("script")
a = p.parse_args()
print("INFO: PyInstaller: a stand-in", flush=True)
name = a.name or os.path.splitext(os.path.basename(a.script))[0]
if "plugins.extra" in a.hidden_import:
    code = "print('the program runs')"
else:
    code = "import sys; print('Traceback (most recent call last):\\nModuleNotFoundError: No module named \\'plugins.extra\\'', file=sys.stderr); sys.exit(1)"
dist = "dist" if a.onefile else os.path.join("dist", name)
os.makedirs(dist, exist_ok=True)
if os.name == "nt":
    import pip._vendor.distlib as d
    launcher = open(os.path.join(os.path.dirname(d.__file__), "t64.exe"), "rb").read()
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as f:
        f.writestr("__main__.py", code)
    data = launcher + b'#!"' + sys.executable.encode() + b'"\r\n' + z.getvalue()
    open(os.path.join(dist, name + ".exe"), "wb").write(data)
else:
    out = os.path.join(dist, name)
    open(out, "w").write("#!" + sys.executable + "\n" + code + "\n")
    os.chmod(out, 0o755)
print("INFO: Build complete", flush=True)
'''

BUILD = r'''
import os, re, zipfile
text = open("pyproject.toml", encoding="utf-8").read()
name, version = (re.search(r'^%s = "(.*)"' % k, text, re.M)[1] for k in ("name", "version"))
os.makedirs("dist", exist_ok=True)
base = name.replace("-", "_") + "-" + version
with zipfile.ZipFile("dist/" + base + "-py3-none-any.whl", "w") as z:
    z.writestr(base + ".dist-info/METADATA", "Name: %s\nVersion: %s\n" % (name, version))
open("dist/" + base + ".tar.gz", "wb").close()
print("Successfully built", base)
'''

# Writes down what it was asked, and only whether a password came: never the password.
TWINE = r'''
import json, os, sys
with open("../uploads.jsonl", "a", encoding="utf-8") as f:
    json.dump({"args": sys.argv[1:], "user": os.environ.get("TWINE_USERNAME"), "password": bool(os.environ.get("TWINE_PASSWORD"))}, f)
    f.write("\n")
if not os.environ.get("TWINE_PASSWORD"):
    print("ERROR    HTTPError: 403 Forbidden: Invalid or non-existent authentication information.")
    sys.exit(1)
print("Uploading", *map(os.path.basename, sys.argv[-2:]))
'''

for name, code in [("PyInstaller", PYINSTALLER), ("build", BUILD), ("twine", TWINE)]:
    (site / name).mkdir(exist_ok=True)
    (site / name / "__init__.py").write_text("")
    (site / name / "__main__.py").write_text(code, encoding="utf-8")

OLD = {
    "demo_lib/__init__.py": "from .client import Client, connect\n__all__ = ['Client', 'connect']\n",
    "demo_lib/client.py": "class Client:\n    def __init__(self, url, timeout=5): ...\n    def send(self, data, retries=3): ...\n    def close(self): ...\n\n\ndef connect(url, timeout=5) -> Client: ...\n\n\ndef legacy(x): ...\n",
}
NEW = {
    "demo_lib/__init__.py": OLD["demo_lib/__init__.py"],
    "demo_lib/client.py": "class Client:\n    def __init__(self, url, *, timeout=30): ...\n    def send(self, data): ...\n    def shut_down(self): ...\n\n\ndef connect(url, timeout=30) -> Client: ...\n\n\ndef stream(url): ...\n",
    # Read, never run: it would leave a mark.
    "demo_lib/boom.py": "open('RAN', 'w').close()\n",
    "CHANGELOG.md": "# Changelog\n\n## 2.0\n\n- `Client.close` is `shut_down` now é\n\n## 1.0\n\n- first\n",
}
META = "Metadata-Version: 2.1\nName: demo-lib\nVersion: %s\nRequires-Python: >=%s\nProject-URL: Changelog, https://example.org/demo-lib/changes\n"

info = site / "demo_lib-1.0.dist-info"
info.mkdir(exist_ok=True)
(site / "demo_lib").mkdir(exist_ok=True)
for path, text in OLD.items():
    (site / path).write_text(text, encoding="utf-8")
(info / "METADATA").write_text(META % ("1.0", "3.8"))
(info / "RECORD").write_text("".join(f"{p},,\n" for p in [*OLD, "demo_lib-1.0.dist-info/METADATA", "demo_lib-1.0.dist-info/RECORD"]))
(info / "INSTALLER").write_text("pip\n")

index = root.parent / "index" / "demo-lib"
index.mkdir(parents=True, exist_ok=True)
wheel = index / "demo_lib-2.0-py3-none-any.whl"
with zipfile.ZipFile(wheel, "w") as z:
    for path, text in NEW.items():
        z.writestr(path, text)
    z.writestr("demo_lib-2.0.dist-info/METADATA", META % ("2.0", "3.9"))
files = [{"filename": wheel.name, "url": wheel.name, "hashes": {"sha256": hashlib.sha256(wheel.read_bytes()).hexdigest()}}]
if os.environ.get("LITEBRISK_IDE_SMOKE_BUILD") == "badsum":
    files[0]["hashes"]["sha256"] = "0" * 64
(index / "index.json").write_text(json.dumps({"files": files}))
