<p align="center">
  <img src="docs/images/litebrisk-ide-logo.png" width="96" height="96" alt="Litebrisk IDE logo">
</p>

<h1 align="center">Litebrisk IDE: a lightweight, open-source PyCharm alternative</h1>

<p align="center">
  <b>A native Python IDE for Windows and Linux, written in Rust. PyCharm's shortcuts, without the wait.</b>
</p>

<p align="center">
  <a href="https://github.com/thirisnospoon/litebrisk-ide/releases/latest"><img src="https://img.shields.io/github/v/release/thirisnospoon/litebrisk-ide?include_prereleases&label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20x64-blue" alt="Platform: Windows and Linux x64">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-green" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  <b><a href="#download">Download for Windows and Linux</a></b>
  · <a href="https://litebrisk.com/">Website</a>
  · <a href="docs/features.md">All features</a>
  · <a href="#frequently-asked-questions">FAQ</a>
  · <a href="docs/building.md">Build from source</a>
</p>

![Litebrisk IDE in action: a notebook with a plot, types shown in the code, the debugger with values next to the lines, passed tests, the Git graph and the light theme](docs/images/litebrisk-ide-demo.webp)

| Same laptop, same project | Litebrisk IDE 0.7.12 | PyCharm 2026.3 |
|---|---|---|
| Launch to the project window | **0.8 s** | 6.3 s |
| Memory once settled, no file open | **70 MB** | 2,000 MB |
| Processes | 1 | 9 |

<sub>Median of three launches. Opening Python files starts the language servers, about 100 MB more for a
small project. The method and the full numbers are in [docs/performance.md](docs/performance.md).</sub>

Litebrisk IDE is a free, lightweight Python IDE that keeps PyCharm's layout, default keymap and
action names, so your habits carry over. Code completion, a debugger, refactoring, pytest, a Git
client, databases and Jupyter notebooks are built in. It is written from scratch in Rust on
[GPUI](https://www.gpui.rs/), the UI framework behind the Zed editor: no JVM, no Electron, and
probably less memory than the browser tab you are reading this in.

It is an independent project, not affiliated with or endorsed by JetBrains
([details](#independence-and-trademarks)).

> [!NOTE]
> **Where it stands:** version 0.8 covers everyday Python work: writing, running, testing,
> debugging and Git. It is a young project by one developer with frequent releases, so you will
> find gaps and the occasional bug. Windows is the most tested platform, the Linux build is newer.
> What is missing is written down in [What it does not do yet](#what-it-does-not-do-yet).

## Download

Get the [latest release](https://github.com/thirisnospoon/litebrisk-ide/releases/latest). It
includes [ty](https://github.com/astral-sh/ty), [ruff](https://github.com/astral-sh/ruff) and
[debugpy](https://github.com/microsoft/debugpy); you only need a Python interpreter to run your
code.

| System | File | |
|---|---|---|
| Windows 10 (1803 or later) and 11, x64 | `litebrisk-ide-<version>-setup.exe` | Installs for your account, no administrator rights |
| Windows, portable | `litebrisk-ide-<version>-windows-x64.zip` | Unpack and run; settings stay in the same folder |
| Linux x64 | `litebrisk-ide-<version>-linux-x64.tar.gz` | Unpack and run, or install with the command below |

**Windows** shows a SmartScreen warning, because the files are not signed with a code-signing
certificate yet. It is right to be suspicious of a stranger's program: choose "More info" → "Run
anyway", or [build it from source](docs/building.md) and trust only yourself.

**Linux** needs X11, Vulkan (`mesa-vulkan-drivers` on Ubuntu and Debian, usually installed with
the desktop) and glibc 2.35 or later, as in Ubuntu 22.04 and Debian 12. To add a menu entry and
the `litebrisk-ide` command, without root:

```sh
tar -xzf litebrisk-ide-<version>-linux-x64.tar.gz
litebrisk-ide-<version>-linux-x64/litebrisk-ide --install
```

`litebrisk-ide --uninstall` removes them. Two optional packages: `libsecret-tools` keeps database
passwords in the keyring, `hunspell` checks spelling.

Updates come from GitHub Releases through Help › Check for Updates. Settings are in
`%USERPROFILE%\Litebrisk IDE` on Windows (in the `data` folder of the portable version) and in
`~/.config/litebrisk-ide` on Linux.

## Features

A few things to try first:

- **Errors in plain words.** Under a traceback, a line says what most likely happened, with your
  own names: "`data` is None: it is what `load()` returned on line 8." The rules are built in: no
  AI, and nothing is sent anywhere.
- **Live results.** Turn on Live in a Python scratch file and see what each line gives while you
  type.
- **Huge files.** Files of hundreds of megabytes open at once and can be edited, searched and
  formatted.
- **Requests of your server.** Start a FastAPI, Django or Flask project and see each request, its SQL
  beside the line that sent it, and repeat one under the debugger.
- **JSON and XML as a tree.** Find, compare and edit values, also in files of hundreds of megabytes.
- **Undo Git Action.** Takes back a commit, merge, rebase or reset, and says beforehand what
  undoing it will do.
- **Run Tests for Changes.** Picks the tests your uncommitted changes can affect, and says why.

And the everyday tools:

| | |
|---|---|
| **Editor** | Multiple carets, live templates, spell check, Local History, Vim mode, 27 color themes, an interface in ten languages |
| **Code insight** | Completion with auto-import, Go to Declaration, Find Usages, inlay types and quick fixes, through ty and ruff |
| **Refactoring** | Rename and Change Signature that follow overrides, fixtures and Django fields; Extract, Inline, Move, Safe Delete, search and replace by structure |
| **Run and debug** | Run configurations, also imported from `.idea`; conditional breakpoints, Smart Step Into, inline values, cProfile |
| **Tests** | pytest and unittest in a tree, coverage, history, auto-test on save; Vitest and Jest too |
| **Git** | Partial commits, a log with a graph, three-way merge, interactive rebase, GitHub pull requests and Actions, GitLab merge requests |
| **Databases** | PostgreSQL, MySQL, SQLite, ClickHouse, Redis, MongoDB, SQL Server and DuckDB, with a console, a data editor and query plans |
| **Web** | Django, FastAPI and Flask routes, Django models and templates, an API page for OpenAPI, an HTTP client, webhooks, JavaScript, TypeScript and Vue |
| **Environments** | venv, uv, Poetry and Conda; interpreters over SSH, in WSL and in Docker; dev containers |
| **Notebooks and data** | Jupyter with plots and a debugger, CSV as a table, Parquet, Excel |

The full list, with the places where Litebrisk IDE deliberately differs from PyCharm, is in
[docs/features.md](docs/features.md).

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

### What it does not do yet

- **No plugins.** On the bright side, no plugin can slow it down either.
- **No macOS build** ([why](#what-about-macos)).
- **Linux** is tested on Ubuntu with X11. Wayland and other distributions are not tested yet.
- **Languages.** Full code insight covers Python, JavaScript, TypeScript and Vue. JSON, TOML,
  YAML, HTML and CSS get highlighting and some navigation, others highlighting only.
- **Notebooks** run and debug cells and show their outputs, but not widgets or interactive plots.
- **Databases.** PostgreSQL, SQLite and Redis (as Valkey) were tried on real databases. The others
  were only tried against stand-ins, so please
  [report](https://github.com/thirisnospoon/litebrisk-ide/issues) what does not work.
- **Depth.** PyCharm has far more features and many more years behind it. If you miss one of them,
  [say so](https://github.com/thirisnospoon/litebrisk-ide/issues).

## Litebrisk IDE vs PyCharm vs VS Code

| | Litebrisk IDE | PyCharm | VS Code |
|---|---|---|---|
| Built with | Rust, native GPU-rendered UI (GPUI) | Java / Kotlin on the IntelliJ Platform (JVM) | TypeScript on Electron (Chromium, Node.js) |
| Python support | Built in | Built in | Through extensions |
| Keymap | PyCharm's default keymap | PyCharm | Its own; keymap extensions exist |
| Databases, Docker, pull requests | Built in | Databases in Pro only | Through extensions |
| Plugins | No | Large marketplace | Large marketplace |
| Platforms | Windows, Linux | Windows, macOS, Linux | Windows, macOS, Linux |
| License | GPL-3.0 | Proprietary; free core features, paid Pro | Code - OSS is MIT; Microsoft's builds are proprietary |
| Maturity | Young (0.8) | Mature | Mature |

## Performance and memory usage

Measured on 0.8.1 with a small project (Windows 11, Ryzen 7 7735HS):

| | 0.8.1 | Limit |
|---|---|---|
| Process start to first frame, project open | 0.33 s | 0.4 s |
| IDE process when idle | 81 MB | 110 MB |
| IDE process after opening and closing 50 tabs | 95 MB | 200 MB |
| Size of the executable | 39.1 MB | 40 MB |

The limits are checked before every release, so if the IDE gets fatter, we notice before you do.
(We did: the limit for the executable was 36 MB until 0.8.1 brought sixty features. The download
stayed the same size.)
Language servers run as separate processes, stop when idle and start again when needed. With a
medium project, ty and TypeScript's server running, everything together took about 300 MB
(measured on 0.7.3). More numbers, and how the comparison with PyCharm was made, are in
[docs/performance.md](docs/performance.md).

We wanted a splash screen: a nice logo, a progress bar, time to make tea. Sadly, the first frame
of Litebrisk IDE is the project itself, and we are not slowing it down to show one.

## Frequently asked questions

**Can it replace PyCharm for everyday Python development?**
For editing, running, debugging, testing and Git on a Python project, it is worth a try. It opens
the same project folder and imports the run configurations from `.idea`, so you can keep both.
Start with a side project, not the production hotfix at 2 a.m.

**PyCharm is slow or uses too much memory. Will Litebrisk IDE help?**
If the startup, the indexing or the RAM usage is what bothers you, probably: those are what it is
built around. If you rely on plugins or on the deeper framework support, check
[what it does not do](#what-it-does-not-do-yet) first.

**Is there a lightweight alternative to PyCharm Community Edition?**
JetBrains no longer ships the Community Edition separately: there is one PyCharm now, with a free
set of core features. Litebrisk IDE is another free option, open source and much lighter, and
still much younger.

**Does it work with Django, FastAPI, Flask and Jupyter notebooks?**
Yes: run configurations, routes and Endpoints for the three frameworks, templates for Django and
Jinja2, and notebooks with plots and a debugger, but without widgets.

**Does it support virtual environments, uv, Conda, WSL and Docker?**
Yes: venv, uv, Poetry and Conda, and interpreters in WSL, in Docker containers and over SSH.

**Can it run on low-end computers?**
It is light on memory and CPU, but it has only been tested on modern hardware so far. Reports from
older machines are welcome; we promise to read them faster than the old machine boots.

**Why does it look a bit like PyCharm, but not quite?**
Because your fingers should feel at home and your eyes should not feel déjà vu. Litebrisk IDE
keeps the habits and draws its own look.

**What happened to Brisk?**
Litebrisk IDE is its new name. Brisk does not update to it: install Litebrisk IDE and uninstall
Brisk. Your settings are copied on the first start.

### What about macOS?

I don't have a MacBook, and writing software for a MacBook without a MacBook turns out to be a bit
tricky. The groundwork is there: everything that depends on the system sits behind its own
interface, and GPUI runs on macOS. What is missing is a Mac to build it on and to use it every day.
If you want to speed this up, an old Apple Silicon one is perfect:
[open an issue](https://github.com/thirisnospoon/litebrisk-ide/issues/new/choose), or chip in
through the [Monobank jar](https://send.monobank.ua/jar/9awV7RDgFa).

## Roadmap

- **Now:** no new features for a while, but fewer bugs, a deeper understanding of Python code and
  better behaviour on large projects, on the way to 1.0. Features you
  [ask for](https://github.com/thirisnospoon/litebrisk-ide/issues) are the exception.
- **Planned:** a macOS build; a local PostgreSQL with one click; Docker containers without Docker
  Desktop or WSL ([design](docs/design/containers.md)).
- **Not started:** plugins.

What changed in each version is on the
[releases page](https://github.com/thirisnospoon/litebrisk-ide/releases). Click **Watch → Custom →
Releases** to hear about the next one.

## Contributing

Ideas count as much as code. There is no committee and no "we'll consider it for 2029": every
[issue](https://github.com/thirisnospoon/litebrisk-ide/issues) is read, and a missing feature or a
shortcut that feels wrong is a good reason to open one. Pull requests are welcome too.

- **Bugs:** include the version, the OS and the steps to reproduce. If the IDE crashed or froze,
  attach `crash.log` and `stall.log` from the settings folder.
- **Code:** [docs/building.md](docs/building.md) explains the build,
  [docs/architecture.md](docs/architecture.md) the crates, [docs/testing.md](docs/testing.md) the
  tests.
- **Translations:** one `.po` file per language, see [docs/translations.md](docs/translations.md).

```sh
git clone https://github.com/thirisnospoon/litebrisk-ide
cd litebrisk-ide
cargo xtask fetch      # ty, ruff and debugpy into vendor/
cargo run --release -p litebrisk-ide -- examples/demo_project
```

You need a stable Rust toolchain (MSVC on Windows) and a Python with pip; Linux also needs
[a few development packages](docs/building.md#on-linux).

## Support the project

Litebrisk IDE is free and built by one developer in Ukraine. If it saved your laptop fan a few
hours of work, you can buy the developer a coffee through a
[Monobank jar](https://send.monobank.ua/jar/9awV7RDgFa) (any Visa or Mastercard, Apple Pay or
Google Pay). A star, a bug report or a mention to a colleague helps just as much and costs nothing.

## Independence and trademarks

Litebrisk IDE is an independently developed software project. It is not affiliated with, endorsed
by, sponsored by or otherwise associated with JetBrains s.r.o.

It follows familiar workflows so that habits carry over. Its source code, icons, artwork and texts
are its own and contain no JetBrains code or assets. PyCharm and other third-party products are
named only to identify them, to describe compatibility (such as the keymap and `.idea` run
configurations) and to compare.

PyCharm, IntelliJ and JetBrains are trademarks of JetBrains s.r.o. All other trademarks are the
property of their respective owners.

## License

Litebrisk IDE is free software under the [GNU General Public License v3.0](LICENSE). The license
covers the IDE, not the code you write in it: work projects, closed projects, anything goes.

If you distribute it or a fork of it, one additional term applies (section 7(b), see
[NOTICE](NOTICE)): keep these lines in the About window and the notices.

```
This software is based on Litebrisk IDE developed by Andrii Yelshyn
Original project: https://github.com/thirisnospoon/litebrisk-ide
```

Releases up to 0.7.13 stay under MIT OR Apache-2.0, as they were published. Bundled third-party
components keep their own licenses, listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
