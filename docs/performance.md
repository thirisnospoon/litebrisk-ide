# Performance and memory usage

How the numbers in the README were measured, and what they leave out.

## Litebrisk IDE on its own

Measured with `cargo xtask budget` on 0.8.1 (release build), Windows 11 Pro,
AMD Ryzen 7 7735HS, 28 GB RAM, opening the bundled `examples\demo_project`. Every
launch uses a fresh settings folder. Numbers are working sets unless noted.

| Metric | 0.8.1 | Limit checked before each release |
|---|---|---|
| `litebrisk-ide.exe` size | 39.1 MB | 40 MB (36 MB before 0.8.1) |
| Portable zip (with ty, ruff, debugpy) | 43.5 MB | 44 MB |
| Startup, process start to first frame with the project open | 0.33 s | 0.4 s |
| IDE process, idle, 5 s after start | 81 MB (91 MB private) | 110 MB |
| IDE process after opening and closing 50 tabs | 95 MB | 200 MB |
| ty language server, peak during that session (separate process) | 97 MB | not checked |
| ruff, peak during that session (separate process) | 16 MB | not checked |
| Medium project with ty and TypeScript's server, everything together (measured on 0.7.3) | about 300 MB | 400 MB |
| Typing in a 5,000-line file with the language servers busy, key to frame (p95) | about 10 ms | 16 ms |

What these numbers do and do not say:

- The IDE process and its helpers are reported separately. ty (types, completion,
  navigation), ruff (inspections, formatting) and TypeScript's server run as child
  processes. Their memory grows with the size of your project; most figures above are
  for a small project. Language servers stop when idle and start again when needed.
- Of the 0.33 s to the first frame, two thirds are GPUI bringing up the window and the GPU
  (`app_run`, about 220 ms). That part varies from day to day: 0.8.0 took 0.27 s when it was
  released and 0.32 to 0.36 s on the day 0.8.1 was measured, no different from 0.8.1.
- A key is drawn right after it is handled instead of on the next refresh tick, so it
  reaches the screen at the next refresh.
- A 10-minute session of opening files, running, searching and Git shows no growth in
  handles or threads, and memory settles after the caches fill.
- The side-by-side numbers with PyCharm are below. If you compare, measure on
  your own machine and project.

## Litebrisk IDE and PyCharm side by side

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
