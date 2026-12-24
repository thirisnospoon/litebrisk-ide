<p align="center">
  <img src="docs/images/litebrisk-ide-logo.png" width="96" height="96" alt="Litebrisk IDE logo">
</p>

<h1 align="center">Litebrisk IDE: a lightweight, open-source PyCharm alternative</h1>

<p align="center">
  <b>PyCharm's workflow and shortcuts. Opens a project in under a second, idles at about 70 MB.</b><br>
  A fast, native Python IDE written in Rust, for developers who like the PyCharm workflow
  but not the sound of their laptop fan.
</p>

<p align="center">
  <a href="https://github.com/thirisnospoon/litebrisk-ide/releases/latest"><img src="https://img.shields.io/github/v/release/thirisnospoon/litebrisk-ide?include_prereleases&label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20x64-blue" alt="Platform: Windows and Linux x64">
  <img src="https://img.shields.io/badge/license-GPL--3.0-green" alt="License: GPL-3.0">
</p>

<p align="center">
  <b><a href="https://github.com/thirisnospoon/litebrisk-ide/releases/latest">Download for Windows and Linux</a></b>
  · <a href="https://litebrisk.com/">Website</a>
  · <a href="docs/features.md">Features</a>
  · <a href="#frequently-asked-questions">FAQ</a>
  · <a href="docs/building.md">Build from source</a>
  · <a href="#support-the-project">Support</a>
</p>

![Litebrisk IDE in action: a notebook with a plot, types shown in the code, the debugger with values next to the lines, passed tests, the Git graph and the light theme](docs/images/litebrisk-ide-demo.webp)

| On the same laptop, same project | Litebrisk IDE 0.7.12 | PyCharm 2026.3 |
|---|---|---|
| Launch to the project window | **0.8 s** | 6.3 s |
| Memory once settled (private bytes) | **70 MB** | 2,000 MB |
| Processes | 1 | 9 |

<sub>Median of three launches, details and method in [Performance and memory usage](#litebrisk-ide-and-pycharm-side-by-side).</sub>

Litebrisk IDE is a free, open source, lightweight Python IDE for Windows and Linux. It keeps
PyCharm's window layout, default keymap and action names, so your habits carry over, with
code completion, a debugger, refactoring, pytest, a Git client, databases and Jupyter
notebooks built in. It is written from scratch in Rust on [GPUI](https://www.gpui.rs/), the GPU-rendered UI
framework behind the Zed editor: no JVM, no Electron. The IDE is a single executable, opens a
project in under a second, and its own process uses about 70 MB of memory while idle (the
language servers run as separate processes; [details](#performance-and-memory-usage)).
Probably less than the browser tab you are reading this in.

Litebrisk IDE is an independent project, not affiliated with or endorsed by JetBrains
([details](#independence-and-trademarks)).

> [!WARNING]
> **Litebrisk IDE is in early development (version 0.8.x) and still raw.** Expect bugs, missing
> features and rough edges. The Linux build is new and less tested than the Windows one. Settings and file formats may
> change between versions. The full list of gaps is in
> [What it does not do (yet)](#what-it-does-not-do-yet).
> Bug reports are very welcome: [open an issue](https://github.com/thirisnospoon/litebrisk-ide/issues).
> It is raw. Not "rare steak" raw anymore, more "medium rare, ask the chef" raw.

Raw, but already useful: you can write, run, test and debug real Python in it, and the
JavaScript and TypeScript next to it. The best
time to try it is now, while your bug report still changes the plan instead of landing in
a backlog of 4,000 issues. Star the repository so you do not lose it, or click **Watch →
Custom → Releases** to hear when a new version is out.

## Help build the IDE you actually want

> [!TIP]
> **Your idea can be in the next release.** Litebrisk IDE is young, small and has no
> committee, no quarterly roadmap review and no "we'll consider it for 2029". If a feature
> is missing, a shortcut feels wrong or something annoys you every day,
> [open an issue](https://github.com/thirisnospoon/litebrisk-ide/issues). Every
> suggestion is read, the good ones are built as fast as possible, and you will usually
> get an answer before your coffee gets cold. Pull requests are welcome too.

### Inspired by PyCharm, not a clone of it

PyCharm got a lot right: the workflow, the shortcuts, the feeling that the IDE knows your
code. Litebrisk IDE takes those ideas as a starting point and does not stop there. The goal
is not to rebuild PyCharm pixel by pixel, but to make an IDE that does what you expect from
PyCharm and then a little more: faster, lighter, and with the small things people have been
asking JetBrains for, some of them for over a decade. We checked. Some of those feature
requests are old enough to drive.

That also sets the rules of the game. Litebrisk IDE borrows ideas, workflows and keyboard
habits, which nobody owns. It does not borrow JetBrains' code, icons, artwork or text, and it
is built from public documentation and years of using IDEs, not by taking PyCharm apart.
Its look is its own and keeps moving further from the original with every release.

## Why a lightweight Python IDE?

Full IDEs are great at Python. They also bring a JVM or a browser engine, hundreds of
megabytes of memory before you open a file, and background indexing you can hear from the
next room through the laptop fan. Lightweight editors start instantly, and then you spend
an evening assembling twelve extensions and learning new shortcuts.

Litebrisk IDE aims at the middle:

- **Native and small.** Compiled Rust, no JVM, no Electron. One executable plus the
  Python tools it drives; an installer if you want Start menu entries, a portable zip
  if you do not.
- **Familiar.** A PyCharm-compatible keymap (Ctrl+B, Shift+F6, Alt+Enter, double Shift
  and the rest), the usual tool windows and run configurations. It can import your
  existing `.idea` run configurations and data sources, so moving in takes minutes, not a
  weekend.
- **Python first.** Completion, navigation, inspections, refactoring, the debugger,
  test runners and the package manager are built in and work out of the box. The web
  side of a Python project (JS, TS, Vue, HTML, CSS) gets real code insight too.
- **Measured.** Size, startup time and memory are checked against fixed limits before
  every release (see below), and leaks with a long-session soak test. If the IDE gets
  fatter, we notice before you do.

Litebrisk IDE is an independent project and is not a copy of PyCharm's code. It follows
PyCharm's workflow and shortcuts; the code, icons and artwork are its own.

## Performance and memory usage

Measured with `cargo xtask budget` on 0.8.0 (release build), Windows 11 Pro,
AMD Ryzen 7 7735HS, 28 GB RAM, opening the bundled `examples\demo_project`. Every
launch uses a fresh settings folder. Numbers are working sets unless noted.

| Metric | 0.8.0 | Limit checked before each release |
|---|---|---|
| `litebrisk-ide.exe` size | 34.1 MB | 36 MB |
| Portable zip (with ty, ruff, debugpy) | 44 MB | 44 MB |
| Startup, process start to first frame with the project open | 0.27 s | 0.4 s |
| IDE process, idle, 5 s after start | 76 MB (85 MB private) | 110 MB |
| IDE process after opening and closing 50 tabs | 95 MB | 200 MB |
| ty language server, peak during that session (separate process) | 95 MB | not checked |
| ruff, peak during that session (separate process) | 13 MB | not checked |
| Medium project with ty and TypeScript's server, everything together (measured on 0.7.3) | about 300 MB | 400 MB |
| Typing in a 5,000-line file with the language servers busy, key to frame (p95) | about 9 ms | 16 ms |

What these numbers do and do not say:

- The IDE process and its helpers are reported separately. ty (types, completion,
  navigation), ruff (inspections, formatting) and TypeScript's server run as child
  processes. Their memory grows with the size of your project; most figures above are
  for a small project. Language servers stop when idle and start again when needed.
- The size limits were raised in this release, from 27 and 40 MB: more databases, document
  formats, inspections and ten interface languages take room. On the same day 0.7.14 started in
  0.25 s; idle memory did not grow.
- Of the 0.27 s to the first frame, half is GPUI bringing up the window and the GPU
  (`app_run`, about 130 ms). Yes, we are that petty about milliseconds.
- A key is drawn right after it is handled instead of on the next refresh tick, so it
  reaches the screen at the next refresh.
- A 10-minute session of opening files, running, searching and Git shows no growth in
  handles or threads, and memory settles after the caches fill.
- The side-by-side numbers with PyCharm are below. If you compare, measure on
  your own machine and project.

### Litebrisk IDE and PyCharm side by side

Measured on 2026-12-21 on the same laptop (Windows 11 Pro, Ryzen 7 7735HS, 28 GB RAM),
opening a copy of `examples\demo_project` with no file open. A script starts the IDE,
times how long until a window titled with the project appears, waits, then adds up the
memory of the IDE process and every process it started. Three launches each; the table
shows the median, the range is in brackets.

| | Litebrisk IDE 0.7.12 | PyCharm 2026.3 |
|---|---|---|
| Launch to the project window | 0.77 s (0.62–0.79) | 6.26 s (5.62–8.67) |
| Private bytes, all processes, once settled | 70 MB | 2,017 MB (1,967–2,027) |
| Working set, all processes | 60–85 MB | 2,494 MB (2,407–2,499) |
| Processes | 1 | 9 (the IDE, 5 browser-engine helpers, fsnotifier, 2 consoles) |

- Launch time runs from the script's start command until the project's window is on
  screen, so it includes Windows creating the process and the script's own polling; the
  IDE's internal measure, process start to first frame, is in the table above.
- Memory was read 30 s after launch for Litebrisk IDE (60 s gave the same) and 60 s
  after launch for PyCharm, once its indexing had finished.
- PyCharm ran with its own default settings (2 GB heap) and an everyday profile with a few
  plugins; its caches were in a fresh folder, so the first launch also built them. A
  differently set up PyCharm will give different numbers.
- With no file open neither IDE has started its Python language server yet. Opening
  Python files adds ty and ruff to Litebrisk IDE (about 100 MB together for a small
  project, see the table above).
- VS Code was not measured: it is not installed on this machine.

We wanted a splash screen like PyCharm's: a nice logo, a progress bar, time to make tea.
Sadly, the first frame of Litebrisk IDE is the project itself, and the splash would never get
on screen. We are not slowing the IDE down to show it.

## Features

![Litebrisk IDE with the project tree, a Python file open in the editor, inlay hints and the toolbar](docs/images/litebrisk-ide.png)

The full list, including the places where Litebrisk IDE deliberately differs from PyCharm, is in
[docs/features.md](docs/features.md). In short:

**Editing**
- Multiple carets and column selection, Extend Selection (Ctrl+W), smart Enter and
  paste, Join Lines, folding, sticky lines, soft wraps, spell check, live templates and
  postfix completion, scratch files, and Local History with a slider through time.
- Find and Replace with regex groups, `\U` / `\L` case changes, a live preview of each
  replacement and saved Replace Sets. Edit › Lines sorts, removes duplicates, trims, reverses
  and shuffles; Insert Sequence numbers the carets.
- Vim mode (off by default): motions, text objects, registers, macros, visual block, `:s`
  and the rest of what fingers remember.
- Brackets colored by depth, the text of a problem at the end of its line, who last
  changed the line with the caret, a color swatch by color literals, cron schedules said in
  words. Each has a switch.
- Paste JSON as Pydantic models, dataclasses or TypedDicts. Copy Code as Picture. Check a
  regular expression with the project's own Python.
- 27 color themes, dark and light, and one made from any picture you like; Distraction Free,
  Zen and Presentation modes; tool window buttons you can move, hide and bring back.

**Files of every kind, also huge ones**
- Files of hundreds of megabytes open at once and can be edited and searched. From 1 GB on
  they are read from the disk as you scroll.
- One key formats a whole file, a JSON of hundreds of megabytes included, in the background
  and as one undo step.
- CSV as a table with sorting and a filter; Excel, Word, PowerPoint and OpenDocument files;
  Parquet; logs with levels and live follow; a hex view for the rest.
- Markdown preview with tables, highlighted code and Mermaid diagrams drawn in place. Tables
  in Markdown are edited with Tab, like in a spreadsheet.
- Jupyter notebooks: run and debug cells, plots, export to HTML, Markdown or Python.

**Code insight** (through [ty](https://github.com/astral-sh/ty) and [ruff](https://github.com/astral-sh/ruff))
- Completion with auto-import, Go to Declaration, Find Usages, Quick Documentation,
  Parameter Info, inlay type hints, and a usages count above each function and class.
- Inspections with Alt+Enter quick fixes, Optimize Imports, Reformat Code (also on save).
- The whole project at a glance: unused code, functions without types, complex functions,
  duplicates, and what has to change for a newer Python.
- Dockerfiles, Compose files, GitHub workflows, `pyproject.toml` and any JSON or YAML with a
  schema: completion, documentation and problems.
- Names from `.env` files: completion, navigation, Find Usages and Rename. Newer versions
  of dependencies next to them and, when you turn it on, known vulnerabilities.
- JavaScript, TypeScript and Vue through their own language servers, CSS classes across
  markup and styles, Tailwind, Django and Jinja2 templates.

**Navigation and refactoring**
- Search Everywhere (double Shift) from an index saved on disk, so it answers as the
  project opens. Go to File / Class / Symbol, File Structure, bookmarks, code tours.
- Find in Files narrowed by a trigram index, so large projects search fast.
- Rename, Extract Variable / Constant / Method / Superclass, Inline, Pull Members Up, Push
  Members Down, Change Signature, Safe Delete and more.
- Diagrams of the project's imports (cycles in red) and of a database's tables.

**Running and debugging**
- Run configurations for scripts, modules, pytest, unittest, FastAPI, Flask and Django,
  compatible with PyCharm's `.idea/runConfigurations`; startup tasks.
- An error in plain words under its traceback: "`data` is None: it is what `load()` returned
  on line 8." The rules are built in, nothing is sent anywhere.
- When a run fails, it helps: an Install button for a missing module, the process that holds a
  busy port, Run Again and Stop Here, and Share Error with secrets hidden.
- Python debugger (debugpy), several programs at once: conditions, exception breakpoints,
  Smart Step Into, inline and return values, View as DataFrame, Stop When Value Changes.
- Show Threads tells what a hung program is doing, without stopping it.
- Live results: what each line gave, beside it, while you type.
- Compare Speed measures two pieces of code against each other; Slow Imports shows where the
  start of a program goes; cProfile puts the times at the functions.

**Testing**
- Test tree with rerun of failed tests, history, coverage and auto-test on save.
- Run Tests for Changes picks the tests your uncommitted changes can affect and says why;
  Run Repeatedly finds the ones that fail at times.
- Vitest and Jest in the same tree, with a debugger.

**Git, GitHub and GitLab**
- Partial commits by change or line, checks before commit (also `pre-commit` hooks and
  forgotten secrets), three-way merge, blame, a log with graph, interactive rebase, stash, shelf.
- Undo Git Action, in plain words, for commits, merges, rebases and resets. Worktrees. A
  friendly `git bisect` that finds the commit that broke it. Tabs that come back with their
  branch.
- Pull requests and GitLab merge requests: conversation, review line by line, checks, merge.
- GitHub Actions: the graph of jobs, steps with their times, logs that open at the first
  error, trends, re-run. Issues, with a branch made for the one you start.

**Databases**
- PostgreSQL, MySQL / MariaDB, SQLite, ClickHouse, Redis and MongoDB with drivers of its own;
  SQL Server and anything else with an ODBC driver; DuckDB through your Python.
- Schema tree, SQL console with completion (also for SQL in Python strings), a data editor that
  shows its SQL before it runs, query history, CSV import, sample data.
- Explain Plan with the expensive steps marked, a comparison of two databases that writes the
  script, and Alembic and Django migrations.

**Web and servers**
- An HTTP client for `.http` files in PyCharm's format: environments, saved answers,
  WebSocket, requests from an OpenAPI schema, mock servers, a check under load.
- Endpoints of Django, FastAPI and Flask; debugging of pages in Chrome or Edge.
- Deployment over SFTP: upload, automatic upload, compare, and a browser of the server's files.

**Environments, remote and containers**
- New Project from a template with its environment, packages, Git repository and run
  configuration ready; Set Up Project does the same for one you cloned.
- venv, uv, Poetry and Conda, and a Python Packages window for all of them.
- SSH, Docker and WSL interpreters: runs, tests, debugging and the console happen there.
- Dev containers, and Docker in Services without Docker Desktop's CLI.

### Free here, paid there

The free part of PyCharm is good, and you may not need more. These are things JetBrains keeps
for PyCharm Pro and Litebrisk IDE has for free, without an account or a subscription:

| | PyCharm, free | PyCharm Pro | Litebrisk IDE |
|---|---|---|---|
| Databases and SQL | No | Yes | Yes |
| Interpreters over SSH, in WSL and in Docker | No | Yes | Yes |
| Django, FastAPI and Flask: templates, routes, Endpoints | No | Yes | Yes |
| JavaScript debugger and test runners | No | Yes | Yes |
| Vue | No | Yes | Yes, through Volar |
| Plots window, tables of data | No | Yes | Yes |

<sub>By JetBrains' [comparison of editions](https://www.jetbrains.com/pycharm/editions/),
checked in December 2026. "Yes" does not mean "equally deep": PyCharm Pro is a mature product
and goes further in most of these rows. If they are your daily work, it earns its price.</sub>

### What it does not do (yet)

- Full code insight covers Python, JavaScript, TypeScript and Vue. JSON, TOML, YAML,
  HTML and CSS get highlighting and some navigation, other languages highlighting only.
- No plugins (on the bright side, no plugin can slow it down either). Notebooks cover running and debugging cells and
  their outputs, not widgets or interactive plots.
- Windows and Linux x64 only; no macOS build yet ([why](#what-about-macos)). The Linux build is new: it is tested on
  Ubuntu with X11. Wayland (supported by GPUI) and other distributions are not tested yet.
- Far fewer features than PyCharm overall. It covers everyday editing, running,
  debugging, testing and Git for a Python project, not everything a full IDE does.

If you need plugins, Jupyter widgets and macOS today, PyCharm is right there, and we will
not be offended. Much.

## Litebrisk IDE vs PyCharm vs VS Code

A factual comparison of how the three are built and what they cover. For measured
startup and memory see [the side-by-side numbers](#litebrisk-ide-and-pycharm-side-by-side).

| | Litebrisk IDE | PyCharm | VS Code |
|---|---|---|---|
| Built with | Rust, native GPU-rendered UI (GPUI) | Java / Kotlin on the IntelliJ Platform (JVM) | TypeScript on Electron (Chromium, Node.js) |
| Python support | Built in; JS, TS and Vue through their own servers | Built in | Through extensions (Python, Pylance, debugger) |
| Keymap | PyCharm's default keymap | PyCharm | Its own; keymap extensions exist |
| Debugger, refactoring, Git, test runners | Yes, basic to solid | Yes, extensive | Yes, through extensions |
| Databases, Docker, pull requests | Yes | Databases in Pro only | Through extensions |
| Plugins | No | Large marketplace | Large marketplace |
| Remote development | SSH, Docker and WSL interpreters, dev containers | Yes | Yes |
| Platforms | Windows 10 (1803 or later) and 11 x64, Linux x64 | Windows, macOS, Linux | Windows, macOS, Linux |
| License | GPL-3.0 | Proprietary; free core features, paid Pro | Code - OSS is MIT; Microsoft's builds are proprietary |
| Maturity | Early (0.8.x) | Mature | Mature |

## Download Litebrisk IDE for Windows and Linux

**Requirements:** Windows 10 (version 1803 or later) or 11, 64-bit, or Linux x64 with X11 (Wayland is not tested yet) and Vulkan
(Ubuntu 22.04 or newer, or a distribution of the same age). A Python interpreter on the machine
to run and debug code (Litebrisk IDE does not bundle Python itself).

The [latest release](https://github.com/thirisnospoon/litebrisk-ide/releases/latest) has two
Windows downloads, the same Litebrisk IDE in both:

- **`litebrisk-ide-<version>-setup.exe`** installs Litebrisk IDE for your account, with no
  administrator rights: Start menu, "Open Folder in Litebrisk IDE" in Explorer, "Open with" for
  code files and the `litebrisk-ide` command (and `brisk`, its old name) in terminals, each of which you can turn off.
  Settings go to `%USERPROFILE%\Litebrisk IDE`.
- **`litebrisk-ide-<version>-windows-x64.zip`** is the portable version: unpack it anywhere and
  run `litebrisk-ide.exe`. Settings stay in a `data` folder next to the executable, so the
  folder can be moved or carried on a USB stick.

On Linux, **`litebrisk-ide-<version>-linux-x64.tar.gz`** runs from wherever it is unpacked.
To install it for your account (menu entry, "Open with", the `litebrisk-ide` command in
`~/.local/bin`), no root needed:

```sh
tar -xzf litebrisk-ide-<version>-linux-x64.tar.gz
litebrisk-ide-<version>-linux-x64/litebrisk-ide --install
```

`litebrisk-ide --uninstall` removes it again; settings stay in `~/.config/litebrisk-ide`. It
needs Vulkan (`mesa-vulkan-drivers` on Ubuntu and Debian, usually installed with the desktop);
`libsecret-tools` lets it keep database passwords in the keyring, `hunspell` checks spelling.

All of them contain [ty](https://github.com/astral-sh/ty),
[ruff](https://github.com/astral-sh/ruff) and
[debugpy](https://github.com/microsoft/debugpy). Litebrisk IDE updates itself from GitHub
Releases (Help › Check for Updates).

**Coming from Brisk?** Litebrisk IDE is the new name of Brisk. Brisk does not update
to it: install Litebrisk IDE anew and uninstall Brisk. On the first start, settings are copied
from `%APPDATA%\Brisk` to `%USERPROFILE%\Litebrisk IDE`, and a project's `.brisk` folder
is read once when the project opens.

Windows SmartScreen will warn you about an unsigned executable from the internet. It is
right to be suspicious; we are just not paying for a code-signing certificate yet. Choose
"More info" → "Run anyway", or build from source and trust only yourself.

### Building from source

You need a stable Rust toolchain (MSVC on Windows) and a Python with pip. On Linux, GPUI also
needs a few development packages, listed in [docs/building.md](docs/building.md#on-linux).

```sh
git clone https://github.com/thirisnospoon/litebrisk-ide
cd litebrisk-ide
cargo xtask fetch      # ty, ruff and debugpy into vendor/
cargo run --release -p litebrisk-ide -- examples/demo_project
```

`cargo xtask package-portable` builds the release zip (the `.tar.gz` on Linux), and
`cargo xtask package-setup` builds both the zip and the Windows installer. See
[docs/building.md](docs/building.md) for details and [docs/testing.md](docs/testing.md)
for the unit and UI smoke tests.

## Who is Litebrisk IDE for?

- Python developers who know PyCharm's shortcuts and want them in a lighter tool.
- People on laptops or machines with limited memory who need a low-memory Python IDE,
  or who keep several projects, Docker, Slack and 40 browser tabs open at once and would
  like the IDE not to be the reason the fan takes off.
- Developers who prefer native desktop applications to Electron or JVM ones.
- Anyone who wants a free, open-source, portable Python IDE they can unpack and run.

If you need plugins or macOS, they are not there yet. Linux is, since 0.7.6, which
surprised us as much as anyone.

## Architecture and technology

The UI is one GPUI crate; everything else is a plain Rust library that can be tested
without a window. Language intelligence comes from proven external tools rather than
being re-implemented: [ty](https://github.com/astral-sh/ty) and TypeScript's server
over the Language Server Protocol, [ruff](https://github.com/astral-sh/ruff) for
linting and formatting, [debugpy](https://github.com/microsoft/debugpy) over the Debug
Adapter Protocol, and [tree-sitter](https://tree-sitter.github.io/) for highlighting and
structure. Language servers start when a file needs them and stop when idle or above a
memory cap. Child processes live in one Windows Job Object (on Linux, in process groups the IDE ends on exit), so nothing outlives the IDE.

| Crate | Purpose |
|---|---|
| `litebrisk-ide` | Window, editor, tool windows, dialogs |
| `text` | Rope buffer, undo, encodings, smart editing |
| `syntax` | tree-sitter parsing, highlighting, folding, outline, intentions |
| `lsp` | Language server client and manager: ty, TypeScript, Biome, Volar, ESLint |
| `refactor` | Rename, Change Signature and Move over a project, and the places they are not sure of |
| `lint` | ruff integration |
| `format` | Reformat Code for files without a formatter in the project |
| `dap` | Debug Adapter Protocol client for debugpy, and a DevTools protocol adapter for browsers and Node |
| `settings` | User settings and `settings.json` |
| `run` | Run configurations (including `.idea` import), test runners, SSH and Docker interpreters, dev containers |
| `git` | Git through the `git` CLI, the commit-graph reader, GitHub pull requests through `gh` |
| `project` | Project tree and the fuzzy file index behind Go to File |
| `index` | Persistent indexes: symbols of the project and of installed packages, trigrams for Find in Files |
| `search` | Find / Replace in Files |
| `web` | Django, FastAPI and Flask routes; CSS and Tailwind awareness |
| `scaffold` | Project templates of the New Project wizard |
| `themes` | Color themes as data, with contrast checks |
| `vim` | The Vim engine, apart from the editor it drives |
| `tabular` | CSV and TSV: rows, sorting, filtering |
| `mermaid` | Mermaid diagrams: parsers and layout |
| `terminal` | ConPTY plus `alacritty_terminal` for VT emulation |
| `docker` | Docker Engine API client for Services and container interpreters |
| `db` | Database access (SQLite, PostgreSQL, MySQL) |
| `history` | Local History: file revisions and labels |
| `keymap` | Actions and the PyCharm keymap |
| `platform` | The OS-specific parts behind one API per concern: processes, Job Object and process groups, trash, secrets, thread priority |
| `update` | Updates from GitHub Releases: check, download, swap in the new files |
| `setup` | The Windows installer |
| `vm` | Groundwork for a Linux VM that runs containers without Docker Desktop (experimental, not used yet) |

Design notes are in [docs/architecture.md](docs/architecture.md).

## Frequently asked questions

**What is Litebrisk IDE?**
A lightweight, open-source Python IDE for Windows and Linux, written in Rust. It has
a familiar workflow and a PyCharm-compatible keymap, and it is free of JVMs, Electron and guilt.

**Is Litebrisk IDE a free and open-source PyCharm alternative?**
Yes. It is free and licensed under GPL-3.0. It is an alternative for
everyday Python work, not a full replacement for PyCharm (see the next answers).

**Is Litebrisk IDE lighter than PyCharm? How much RAM does it use?**
The IDE process uses about 70 MB while idle. With a medium project open and both ty and
TypeScript's server running, Litebrisk IDE and all its helpers together use about 300 MB.
On the same laptop and project PyCharm settled at about 2,000 MB; see
[the side-by-side numbers](#litebrisk-ide-and-pycharm-side-by-side) for how that was measured.

**PyCharm is slow or uses too much memory. Will Litebrisk IDE help?**
If the startup, the indexing or the RAM usage is what bothers you, probably: those are what it
is built around. If you rely on plugins or on the deeper framework support, check
[what it does not do](#what-it-does-not-do-yet) first.

**Is there a lightweight alternative to PyCharm Community Edition?**
JetBrains no longer ships the Community Edition separately: there is one PyCharm now, with a
free set of core features. Litebrisk IDE is another free option, open source and much
lighter, and still much younger.

**Is Litebrisk IDE written in Rust? Does it use Electron?**
It is written in Rust on GPUI and draws its UI on the GPU. There is no Electron,
browser engine or JVM.

**Does Litebrisk IDE support Python debugging?**
Yes, through debugpy: breakpoints, conditions, exception breakpoints, stepping,
Evaluate, Watches and Attach to Process.

**Does Litebrisk IDE support code completion and refactoring?**
Yes. Completion and navigation come from ty; Rename, Extract, Inline, Generate and
other refactorings are built in.

**Does it work with Django, FastAPI, Flask and Jupyter notebooks?**
Yes. Run configurations, routes and Endpoints for the three frameworks, templates for Django and
Jinja2, and notebooks with plots and a debugger, but without widgets.

**Does it support virtual environments, uv, Conda, WSL and Docker?**
Yes: venv, uv, Poetry and Conda, and interpreters in WSL, in Docker containers and over SSH.

**Is there a free alternative to PyCharm Pro's database tools?**
Litebrisk IDE has them built in and free: PostgreSQL, MySQL, SQLite, ClickHouse, Redis,
MongoDB, SQL Server and others, with a console, a data editor, query plans and diagrams. See
[what is free here and paid there](#free-here-paid-there).

**Can it open very large files?**
Yes. Files of hundreds of megabytes can be edited, searched and formatted; from 1 GB on they
are read-only and read from the disk as you scroll.

**Does it have Vim keybindings and dark themes?**
Both. Vim mode is a switch in Settings › Editor › Vim, and there are 27 themes, most of them
dark.

**Can Litebrisk IDE run on low-end computers?**
It is meant to be a fast Python IDE that is light on memory and CPU, but it has only
been tested on modern hardware so far. Reports from older machines are welcome; we
promise to read them faster than the old machine boots.

**Which operating systems does Litebrisk IDE support?**
Windows 10 (version 1803 or later) and 11, 64-bit, and Linux x64 (tested with X11; Wayland is not tested yet).
macOS is waiting for a Mac: see [What about macOS?](#what-about-macos)

**Why does it look a bit like PyCharm, but not quite?**
Because your fingers should feel at home and your eyes should not feel déjà vu. Litebrisk
IDE keeps the habits and draws its own look.

**Can Litebrisk IDE replace PyCharm for everyday Python development?**
For everyday editing, running, debugging, testing and Git on a Python project, it is
worth a try today. Start with a side project, not the production hotfix at 2 a.m.

**What are the differences between Litebrisk IDE and VS Code?**
VS Code is a general-purpose editor on Electron that gets Python support from
extensions. Litebrisk IDE is a native code editor and IDE made for Python projects first, with
PyCharm's workflow built in, and far less mature.

## Roadmap

- **Released:** everything in [docs/features.md](docs/features.md) that is in the
  latest release.
- **New in 0.8.0:** well over a hundred features. Errors in
  plain words, live results beside the code, files of hundreds of megabytes, Vim mode, 27
  themes, GitHub Actions and Issues, GitLab, Undo Git Action, six more kinds of databases,
  deployment over SFTP, WSL and Conda interpreters, inspections of the whole project. The
  [release notes](https://github.com/thirisnospoon/litebrisk-ide/releases) say what to try first.
- **New in 0.7.14:** the license is now GPL-3.0 (see [License](#license)); Help › About;
  Ruff and ty problems stay current after a config change.
- **Earlier:** each version's notes are on the
  [releases page](https://github.com/thirisnospoon/litebrisk-ide/releases).
- **Planned:** a macOS build; a local PostgreSQL with one click; Docker containers
  without Docker Desktop or WSL ([design](docs/design/containers.md)).
- **Idea:** LitebriskAPI, a FastAPI application generated from a visual model of entities
  and relations, which stays editable visually and by hand: an API in two clicks, three
  if you read the dialog ([design](docs/design/litebriskapi.md)).
- **Not started:** plugins.

## Contributing

Issues and pull requests are welcome.

- Bugs and feature requests: [GitHub issues](https://github.com/thirisnospoon/litebrisk-ide/issues).
  For a bug, include the Litebrisk IDE version, the OS and its version, and steps to reproduce.
- Code: build with the steps above, run `cargo test --workspace`, and see
  [docs/testing.md](docs/testing.md) for the UI smoke tests. Keep changes inside the
  size and memory budget (`scripts\budget.ps1`).
- Translations: a `.po` file per language, see [docs/translations.md](docs/translations.md).
- Code, comments and docs are in English. Bug reports may be emotional, as long as they
  include steps to reproduce.
- If the IDE crashed or froze, attach `crash.log` and `stall.log` from the settings folder
  (`%USERPROFILE%\Litebrisk IDE` or `~/.config/litebrisk-ide`). They say where it happened,
  which beats "it broke" by a comfortable margin.

## What about macOS?

I don't have a MacBook, and writing software for a MacBook without a MacBook turns out to
be a bit tricky. The code is ready for it: everything that depends on the system sits behind
its own interface, and GPUI, the UI framework, runs on macOS. What is missing is the Mac
to build it on and to try it every day.

If you want Litebrisk IDE on your Mac, you can speed this up: send me a MacBook by mail
(an old Apple Silicon one is perfect; [open an issue](https://github.com/thirisnospoon/litebrisk-ide/issues/new/choose)
and we will sort out the shipping), or chip in through the
[Monobank jar](https://send.monobank.ua/jar/9awV7RDgFa). The day I get a Mac, I start, and
I give you my word: the macOS version comes out the next day.

## Support the project

Litebrisk IDE is free and built by one developer in Ukraine. If it saved your laptop fan a few hours of work, you can buy the developer
a coffee through a [Monobank jar](https://send.monobank.ua/jar/9awV7RDgFa) (any Visa or
Mastercard, Apple Pay or Google Pay). A star, a bug report or a mention to a colleague
helps just as much and costs nothing.

## Independence and trademarks

Litebrisk IDE is an independently developed software project. It is not affiliated with,
endorsed by, sponsored by or otherwise associated with JetBrains s.r.o.

References to PyCharm and other third-party products are made only to identify them, to
describe compatibility (such as the keymap and `.idea` run configurations) and to compare.
Litebrisk IDE follows familiar workflows so that habits carry over; its source code, icons,
artwork and texts are its own and contain no JetBrains code or assets.

PyCharm, IntelliJ and JetBrains are trademarks of JetBrains s.r.o. All other trademarks are
the property of their respective owners.

Third-party components are distributed under their own licenses, listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

## License

Litebrisk IDE is free software under the [GNU General Public License v3.0](LICENSE), with
one additional term allowed by its section 7(b): keep the credit line below (see
[NOTICE](NOTICE)).

Up to 0.7.13 it was MIT OR Apache-2.0. Then I read the fine print, saw that it lets anyone
rename the IDE, close the source and sell it without a word about where it came from,
clutched my head, and switched to GPLv3. Fork it, change it, even sell it: just keep it
open and keep this line in the About window and the notices:

```
This software is based on Litebrisk IDE developed by Andrii Yelshyn
Original project: https://github.com/thirisnospoon/litebrisk-ide
```

For you as a user nothing changes: the license covers the IDE itself, not the code you
write in it. Work projects, closed projects, anything goes.

Releases up to 0.7.13 stay under MIT OR Apache-2.0, as they were published.

Bundled third-party components keep their own licenses: Lucide icons (ISC),
ty and ruff (MIT), debugpy (MIT), and the Rust crates compiled into `litebrisk-ide.exe`.
Their full texts are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), which
`scripts\third-party-notices.ps1` regenerates and the release zip includes.
