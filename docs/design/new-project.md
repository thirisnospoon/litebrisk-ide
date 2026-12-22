# New Project

Status: built. What it does today is in [features.md](../features.md#projects); this page
keeps the reasons.

Goal: File › New Project gives a ready-to-run Python project in one short dialog. You get a
folder with a working environment, the framework installed, a run configuration that starts
it, Git and, if you want it, a GitHub repository.

## Principles

- **One window, no steps.** Everything fits one dialog at 1093x614. The common case is:
  type a name, pick a template, press Enter. Everything else has a sensible default.
- **The frameworks write their own code where they can.** Django's files come from
  `django-admin startproject`, so they always match the installed version. Our own files
  are a few lines each: a hello-world that runs and a test that passes.
- **Nothing is hidden.** The dialog shows the full path before it creates anything.
  Creation shows each step as it runs. A step that fails says why, and the files made so
  far stay where they are.
- **No new account, token or service.** uv, Git and the GitHub CLI are used when they are
  installed. Without them, the matching options are greyed out with a one-line reason.

## The dialog

```
+- New Project ---------------------------------------------------------------+
| Pure Python       | A web API with a test, run by uvicorn                   |
| FastAPI           | Name:      [my-project                             ]    |
| Django            | Location:  [C:\Users\me\Projects        ] [Browse...]    |
| Flask             | Python:    [Python 3.14.0 - C:\...\python.exe     v]    |
| Command Line App  | Packages:  ( ) uv   (o) pip + venv   ( ) None           |
| Library           | Git:       [x] Git repository   [ ] GitHub repository   |
| Notebook          |                                                         |
| Empty Project     |                                                         |
|                                                                             |
| Creates C:\Users\me\Projects\my-project             [Cancel]  [Create]     |
+-----------------------------------------------------------------------------+
```

- **Templates** are on the left. Up and Down switch between them, and the
  description of the selected one is above Name (one under every name made the list too
  tall for a small window).
- **Name** is the folder name. The Python package name is derived from it: `my-project`
  becomes `my_project`. A name that is invalid on Windows or Linux, or that already exists
  in Location, is shown in red with the reason.
- **Location** is the parent folder. The default comes from `default_parent`, the same one
  the clone dialog uses: the folder where your recent projects live. Browse opens the
  system folder dialog.
- **Python** lists the interpreters found on the machine (`interp::discover_all`). When uv
  is available, it also lists versions uv can download, marked "uv downloads it". When
  uv is missing, the last entry is "More versions… (installs uv)". The default is the
  newest version already installed.
- **Packages:**
  - **uv** (the default when uv is found) writes `pyproject.toml` with the dependencies and
    runs `uv sync --python <version>`. That creates `.venv` and `uv.lock`, so the IDE opens
    it as a uv project.
  - **pip + venv** runs `<python> -m venv .venv`, then
    `.venv/python -m pip install <dependencies>`.
  - **none** writes the files only (and greys out the framework install).
- **Git repository** (on when `git` is found) runs `git init`, with a `.gitignore` for
  Python, `.venv` and the IDE folder.
- **GitHub repository** is enabled when `gh` is found and signed in. It needs Git. It
  commits everything as "Initial commit", then runs
  `gh repo create <name> --private|--public --source . --remote origin --push`. Private is
  the default.
- **Template options** take one row, shown only for templates that have them:
  - Django: "5.2 LTS instead of the latest" (`django~=5.2.0`).
  - Notebook: "pandas and matplotlib".
- **Footer:** the full path to be created, then Cancel and Create. It stays in view: a short
  window scrolls the form above it. Enter means Create, Esc
  means Cancel.
- **While creating,** the form is replaced by the list of steps: Create folder, Write
  files, Download Python 3.13, Install packages, Create Django project, Git, GitHub. Each
  step shows a spinner, ✓ or ✗; a failed step shows the tool's error line. Cancel stops the
  running tool. A failed step keeps everything made so far, and the dialog offers
  "Open Anyway".
- **When done,** the project opens through the usual This Window / New Window choice. Its
  run configuration is selected, and the main file is open in the editor.

## Templates

| Template     | Files written                                                                 | Dependencies                    | Run configurations                      |
|--------------|-------------------------------------------------------------------------------|---------------------------------|-----------------------------------------|
| Pure Python  | `main.py`                                                                     | none                            | Python `main.py`                        |
| FastAPI      | `app/__init__.py`, `app/main.py`, `tests/test_main.py`                        | fastapi, uvicorn; dev: pytest, httpx | FastAPI `app.main:app`, pytest     |
| Django       | from `django-admin startproject <pkg> .`                                     | django (or django~=5.2.0)       | Django Server `manage.py`, Django tests |
| Flask        | `app.py`, `tests/test_app.py`                                                 | flask; dev: pytest              | Flask `app`, pytest                     |
| Command line | `src/<pkg>/__init__.py`, `__main__.py`, `cli.py` (argparse), `tests/test_cli.py` | dev: pytest                  | Python module `<pkg>`, pytest           |
| Library      | `src/<pkg>/__init__.py`, `tests/test_<pkg>.py`                                | dev: pytest                     | pytest                                  |
| Notebook     | `notebook.ipynb`                                                              | ipykernel (+ pandas, matplotlib) | none                                   |
| Empty        | none                                                                          | none                            | none                                    |

Every template except Empty also writes `pyproject.toml` (name, version 0.1.0,
`requires-python`, dependencies, and `[dependency-groups] dev` for test tools), a
`README.md` with how to run it, and `.gitignore` when Git is on. Command line and Library
use the src layout with a hatchling build backend, so `uv sync` installs the package in
editable mode.

## How it is built

- **`crates/scaffold`** (new, no GPUI). It holds:
  - `Template` and `Options`;
  - `files(&Options) -> Vec<(PathBuf, String)>`: pure, unit-tested for each template;
  - `run_file(&Options) -> run::config::RunFile`: the run configurations, with the first
    one selected;
  - `steps(&Options) -> Vec<Step>`;
  - `run_step(step, &Options, cancel) -> Result<(), String>`, which uses `run::env`
    (venv, uv) and `git` (init, commit, `gh`).

  Package names, `pyproject.toml` text and the step list are all unit tests. The steps
  that call tools are covered by a smoke.
- **`workspace/new_project_ui.rs`** holds the dialog, built from `clone_ui`'s parts
  (`Editor` fields, `dialog_frame`, `button`) plus the checkbox and dropdown from Settings.
- **uv:**
  - `run::pyproj::find_tool(Manager::Uv)` finds it as today.
  - The versions uv can download come from `uv python list --output-format json`, read in
    the background when the dialog opens.
  - "More versions… (installs uv)" creates an IDE-owned venv in `<settings folder>/tools/uv` with the
    chosen base Python and runs `pip install uv` there. `find_tool` also looks in that
    folder. Nothing goes on PATH and no administrator rights are needed.
- **The folder dialog** used by New Project's Browse, Open… and the clone dialog's Browse
  becomes the system one (`cx.prompt_for_paths` with `directories: true`; on Windows that is
  `IFileOpenDialog` with `FOS_PICKFOLDERS`). On Linux without an xdg portal the native
  dialog fails, and the IDE falls back to its own folder picker.
- **Recent projects:**
  - File › Recent Projects becomes a submenu with the recent projects, each opening in a
    new window, then "Manage Recent Projects…" (the Projects popup).
  - The Projects popup gets a "Recent Projects" heading above the list.

## Not in the first version

- Framework versions other than Django's (FastAPI and Flask: latest is what people want).
- Custom templates of your own (a folder of files with placeholders). The template data is
  kept simple so this can come later.
- Docker files, CI files, a database choice. They can come back as template options if
  people ask.
- Poetry as a package manager: uv covers it, and Poetry projects still open as before.

## Tests

- Unit tests in `scaffold`: package names, the files and `pyproject.toml` of each template,
  the run configurations, the steps for each combination of options, and refusal of bad
  names and existing folders.
- Smoke `SMOKE_NEWPROJ`:
  - creates Pure Python with pip + venv and Git, and checks the files, `.venv`, the
    repository and the selected run configuration;
  - creates FastAPI with pip offline, and checks that the failed step is shown, the files
    stay and Open Anyway works.
- `cargo test -p scaffold --test online -- --ignored` makes every template with real
  packages and runs each project's own tests.

  The uv and GitHub steps are checked by hand. A real `gh repo create` makes a repository
  on the owner's account, so it is not part of the smoke.
- `ui-shot` at 1093x614: the dialog for each template, the progress view, and an error.
