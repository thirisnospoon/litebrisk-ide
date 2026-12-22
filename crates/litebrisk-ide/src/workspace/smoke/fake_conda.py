"""A stand-in for conda, for the CONDA smoke on machines without it: the commands Litebrisk
IDE uses, on environments made of a copied python.exe. Nothing is downloaded."""
import json
import os
import shutil
import sys

PACKAGES = {"numpy": "2.1.0", "scipy": "1.14.0", "python": "", "pip": "", "rich": "13.7.0"}
NEEDS = {"scipy": ["numpy >=1.23", "python"], "pip": ["python"], "numpy": ["python"]}


def option(args, name):
    return args[args.index(name) + 1] if name in args else None


def add(prefix, name, version):
    meta = os.path.join(prefix, "conda-meta")
    os.makedirs(meta, exist_ok=True)
    with open(os.path.join(meta, f"{name}-{version}-py_0.json"), "w") as f:
        json.dump({"name": name, "version": version, "depends": NEEDS.get(name, [])}, f)
    if name in ("numpy", "scipy", "rich"):
        site = os.path.join(prefix, "Lib", "site-packages")
        info = os.path.join(site, f"{name}-{version}.dist-info")
        os.makedirs(info, exist_ok=True)
        os.makedirs(os.path.join(site, name), exist_ok=True)
        open(os.path.join(site, name, "__init__.py"), "w").close()
        for file, text in {"METADATA": f"Name: {name}\nVersion: {version}\n", "INSTALLER": "conda\n", "RECORD": f"{name}/__init__.py,,\n"}.items():
            with open(os.path.join(info, file), "w") as f:
                f.write(text)


def drop(prefix, name):
    meta = os.path.join(prefix, "conda-meta")
    for f in os.listdir(meta):
        if f.rsplit("-", 2)[0] == name:
            os.remove(os.path.join(meta, f))


def make(prefix):
    base = sys.base_prefix
    os.makedirs(os.path.join(prefix, "Lib", "site-packages"))
    for f in os.listdir(base):
        if f.endswith((".exe", ".dll")):
            shutil.copy(os.path.join(base, f), prefix)
    shutil.copytree(os.path.join(base, "Lib", "site-packages", "pip"), os.path.join(prefix, "Lib", "site-packages", "pip"))
    # python.exe then uses the original's library and this folder's packages.
    name = f"python{sys.version_info[0]}{sys.version_info[1]}._pth"
    with open(os.path.join(prefix, name), "w", encoding="utf-8") as f:
        f.write("\n".join([os.path.join(base, "Lib"), os.path.join(base, "DLLs"), "Lib\\site-packages", "import site", ""]))
    add(prefix, "python", ".".join(map(str, sys.version_info[:3])))
    add(prefix, "pip", "24.0")


def main():
    args = sys.argv[1:]
    prefix = option(args, "-p")
    print("fake conda", " ".join(args), file=sys.stderr if "--json" in args else sys.stdout, flush=True)
    if args[:2] == ["env", "create"]:
        make(prefix)
        with open(option(args, "-f"), encoding="utf-8") as f:
            wanted = [line.strip()[2:].split("=")[0] for line in f if line.strip().startswith("- ")]
        for name in wanted:
            if name in ("numpy", "scipy"):
                add(prefix, name, PACKAGES[name])
        with open(os.path.join(prefix, "conda-meta", "state"), "w") as f:
            json.dump({"env_vars": {"FROM_CONDA": "yes"}}, f)
    elif args[0] == "create":
        make(prefix)
    elif args[0] == "install":
        name = args[-1].split("=")[0]
        if name not in PACKAGES:
            sys.exit(f"PackagesNotFoundError: The following packages are not available from current channels:\n\n  - {name}")
        add(prefix, name, PACKAGES[name])
    elif args[0] == "remove":
        drop(prefix, args[-1])
    elif args[0] == "update" and "--json" in args:
        print(json.dumps({"actions": {"LINK": [{"name": "numpy", "version": "2.2.0"}]}}))
    elif args[0] == "update":
        drop(prefix, args[-1])
        add(prefix, args[-1], "2.2.0")
    else:
        sys.exit("CondaError: unknown command")


main()
