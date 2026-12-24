# Where features live

The IDE has more than a hundred features, and a new user should see almost none of them until
the moment they are needed. This page says where a feature goes, so that the window stays as
calm with 200 features as it was with 20.

## Rules

1. **People coming from PyCharm find it where they expect it.** If PyCharm has the function,
   its place, name, shortcut and steps are the same here: the same menu, tool window, tab,
   dialog and settings page. We do not improve on the place. Icons, texts and code are ours.
2. **Otherwise the feature appears at the thing it works on**, in the first place of this list
   that fits:
   1. at the spot in the code: `Alt+Enter`, a gutter icon, a hint at the end of the line;
   2. in the context menu of the object (a test, a table, a commit, a file);
   3. in the tool window that already shows the object: an icon in its toolbar if it is used
      daily, else its `⋮` menu;
   4. in the main menu, in the group of its relatives.
3. **Everything is in Find Action** (`Ctrl+Shift+A`), and so is every switch. A feature that is
   only there is fine for rare work.
4. **No new buttons in the main toolbar and the status bar**, and no new tool window when a tab
   of an existing one will do. A tool window that is not in PyCharm gets a stripe button only
   in projects that have something to show in it.
5. **Context decides.** What cannot work here is not shown: no Django entry without Django, no
   GitLab entry on a GitHub remote. An entry that usually works but not now is greyed out; run
   from Find Action it says why it cannot work.
6. **A view of a file is a switch of its tab**, in the top-right corner of the editor, as in
   Markdown: Text, Split, Table, Preview. It is there only for files that have another view.
7. **The IDE speaks first at most once.** One balloon at a time, with "Don't ask again" or
   "Never for this project". `workspace/balloons.rs` has them all in the order of importance:
   what answers the user's own action comes first and at once; after the user has answered one
   that came by itself, no other comes by itself for five minutes. What can wait goes to an
   empty editor area or a `⋮` menu.
8. **Hints in the code stay quiet.** One hint at the end of a line: a problem wins over a test
   result, that over a value, that over a note about the line's own code (a newer version, cron
   in words), that over a bookmark, a time and blame. Muted color, details on hover.
9. **Settings** are on the page where PyCharm has them, otherwise next to their relatives. One
   switch per feature, not one per detail.
10. **Nothing asks the network by itself** about the user's project until the user has asked for
    it at the place where it helps: newer package versions, known vulnerabilities.

## Menus

- The main menu is declared in one table, `workspace/main_menu.rs`. A new action goes into
  `MENUS`, or into `NOT_IN_MENUS` with the place it has instead; a test asks for one of the two,
  and another keeps every menu at 22 rows, what a 13" screen has room for.
- What needs a certain project or file (Django, conda, GitLab, a notebook, a request file) is in
  the menu only there: `in_main_menu`.
- The context menus of the editor, a tab and a file in the project tree have the same parts under
  the same names: Open In, Local History, Git. In the editor: Copy / Paste Special, Go To,
  Refactor, Folding. What belongs to code is not in the menu of a plain text file.
- A title ends in "…" when more is asked before anything happens.

## Settings

A page is data in `workspace/settings_ui/`: a row names the setting as `settings.json` does, and
drawing, the order of Tab, the search and Find Action all go by that. Tests check that every
setting is on exactly one page and that a row changes only its own setting. What is no list of
settings is drawn by a function (`Page::own`), as Project Structure is.

| Page | What is there |
| --- | --- |
| Appearance & Behavior › Appearance | theme, language, style, size, animations, project colors, memory figure, taskbar |
| … › Presentation | pressed shortcuts, size of Presentation Mode |
| … › Notifications | sound, shortcut hints |
| … › System Settings | updates, My Productivity, offers for projects |
| Keymap | opens the list of shortcuts |
| Editor › General | scrolling, caret, soft wraps |
| … › General › Appearance | what is drawn in the code, and what stands after a line |
| … › General › Editor Tabs | rows and limit |
| Editor › Code Editing, Font, Color Scheme, Code Style, Inspections, File Types, Inlay Hints, Natural Languages, Vim | by their names |
| Version Control, › GitHub | branches, undo, commit; Actions, issues |
| Project › Python Interpreter, Project Structure | the interpreter in use; marked folders |
| Build, Execution, Deployment › Run and Tests, Deployment | help with failed runs, links, tests; the server |
| Languages & Frameworks › Biome, Template Languages | |
| Tools › Actions on Save, Python Integrated Tools, Python Plots, Startup Tasks | |

A setting that belongs to one window only stays there: the page size of a table, the look of Copy
Code as Picture, the order of the tool window buttons.

## The second batch of 0.8.0

| Feature | Place | PyCharm |
| --- | --- | --- |
| Large files (8 MB and more) | their own view in the tab; one quiet line above the text says what is off | opens them read-only or without code insight |
| Log view | the switch in the corner of a log file's tab, View › Active Editor | plugin |
| Hex view | the tab of a file that is not text | plugin |
| Minify JSON, Sort JSON Keys | `Alt+Enter` in a JSON file, Find Action | plugins |
| Completion, docs and problems in notebook cells | in the cell | same |
| Value beside the line | `Alt+Enter` and a shortcut; in the Run menu's debugging group | none |
| Live scratch | a switch in the tab's corner of a scratch file | none |
| Debug several programs | tabs of the Debug window; Compound configurations | same |
| Run again and stop at the failure | link under the traceback; context menu of a failed test | none |
| Function times | hints in the code after Profile; off with the Profiler tab | none |
| Who uses the memory | click on the memory indicator | indicator is the same |
| Regex playground | `Alt+Enter` › Check RegExp | same |
| Color swatches | gutter icon at the line; click opens the picker | same |
| Cron in words | hint in the code | none |
| Forgotten prints | Commit window, gear › Before Commit | same group |
| Drop a data file | dropping into the editor | none |
| Create Test | `Ctrl+Shift+T` › Create New Test… | same |
| Duplicate code | Code › Analyze Code › Locate Duplicates… | same |
| Set Up Project | one balloon; Tools menu | similar balloon |
| Link from the clipboard | empty editor area; prefilled Get from Version Control | none |
| Check Requirements | hints in `requirements.txt`; Tools › Sync Python Requirements… | same |
| Conda | Add Interpreter › Conda; Python Packages | same |
| Where you left off | empty editor area | none |
| SQL completion | the console | same |
| SQL in Python strings | in the string; `Alt+Enter` › Run Query in Console | same |
| Database diagram | tree context menu › Diagrams › Show Diagram… (`Ctrl+Alt+Shift+U`) | same |
| Project map | Project tree context menu › Diagrams › Show Diagram… | same |
| Failed test in the code | hint at the line | same idea |
| Errors in plain words | under the traceback in the console | none |
| Share an error | context menu of the console and the `⋮` of the Run window | none |
| Open the site | link at the address; Open in Browser in the Run toolbar while a server runs | similar |
| Sound when done | Settings › Appearance & Behavior › Notifications | same page |
| Run from README | gutter run icon at the command | same |
| History slider | Local History › Show Time Line; the `⋮` of Show History | none |
| Presentation mode | View › Appearance › Enter Presentation Mode | same |
| My day | Help › My Productivity | same place |
| Theme from a picture | Settings › Appearance & Behavior › Appearance, under the themes | none |
| SFTP deployment | Tools › Deployment; Settings › Build, Execution, Deployment › Deployment | same |
| GitLab | Git › GitLab; Merge Requests window, only with a GitLab remote | same |
| Folder comparison | two folders selected, `Ctrl+D` Compare Directories | same |

## Next

| Feature | Place | PyCharm |
| --- | --- | --- |
| What a hung program is doing | `⋮` of the Run window; the memory popup | thread dump, same place |
| Vulnerable packages | hints in requirements files; Problems › Vulnerable Dependencies | same |
| Log files | view switch of a `.log` tab | none |
| Stop when a value changes | Variables context menu; listed in Breakpoints | similar |
| Migrations | Tools › Run manage.py Task… and Alembic next to it; the list as a tab of Services | same start |
| Requests from an OpenAPI schema | gutter icon in the schema; Endpoints context menu | same |
| WebSocket | `WEBSOCKET` requests in `.http`; answers in Services | same |
| Redis, MongoDB | Database window, data source types | same |
| Files on the server | Tools › Deployment › Browse Remote Host | same |
| pre-commit hooks | Commit window, gear › Run Git hooks; failures in Problems | same |
| Worktrees | Git › Worktrees; Branches popup | same |
| Which commit broke it | Git log context menu › Bisect | none |
| Docstring skeleton | typing `"""` and Enter; `Alt+Enter` › Insert documentation string stub | same |
| Markdown tables | handles at the table being edited; Tab and Enter in it | same |
| Notebook export | File › Export Notebook To | same |
| Layouts | Window › Layouts | same |
| Tests for the changes | Run menu; `⋮` of the test tree; Before Commit | none |
| Unreliable tests, repeat until failure | context menu of a test | same (repeat) |
| Compare the speed of two variants | `Alt+Enter` on two selections; Python Console | none |
| Slow imports | a tab of the Profiler | none |
| Unused code, untyped code | Code › Inspect Code…, groups of the result | same |
| Search and replace by structure | Edit › Find › Search Structurally…, Replace Structurally…; results in Find | same |
| Import cycles | Code › Analyze Code › Cyclic Dependencies…, a tab of Inspect Code; from the project diagram | similar |
| Types from a run | the Typed Code tab of Inspect Code; Find Action | none |
| Explain dense code | `Alt+Enter` on it; Quick Documentation when there is none | none |
| Pinned fragment | `Alt+Enter` on a selection; a strip above the editors | none |
| Focus Mode | View › Active Editor; Settings › Editor › General › Appearance | none |
| Safe rename: question about the base, unticked uncertain places | `Shift+F6`; Refactoring Preview in the Find window | same |
| Possible usages | a group of Find Usages | dynamic usages, same place |
| Update calls after a signature edited by hand | behind the `def` line; `Alt+Enter` | `Alt+Enter`, gutter |
| Module into a package and back | Refactor › Convert to Python Package / Module; Project context menu, where it applies | same |
| Extract Method: the same code elsewhere | the popup of Extract Method | same |
| Upgrade to a newer Python | Code › Inspect Code…, with Fix All; `Alt+Enter` | similar |
| Issues | Tools › Tasks & Contexts › Open Task…; the list next to Pull Requests | same start |
| GitHub Actions | its own tab next to Pull Requests; a mark at the commit in the log and in the branch widget | none |
| Code tours | Project tree and View › Tool Windows, only with `.tours` | none |
| Private notes | bookmarks with a description, Bookmarks window | same |
| Template with data | view switch of the tab | none |
| JSON, XML, YAML and TOML as a tree or a table | view switch of the tab; View › Active Editor; an icon at an HTTP answer | none |
| Path of a value | breadcrumbs; Go to Line takes a path; Edit › Copy Path of the Value | similar (Copy Path) |
| JSON, YAML, TOML into each other | Edit menu next to Convert Selection; `Alt+Enter` | none |
| Compare tables | View › Compare Tables…, Project context menu | similar |
| Steps of a chain of a DataFrame | `Alt+Enter`; Run › Debugging Actions | none |
| Production and read-only databases | Data Source dialog; the frame of the tab | read-only in the dialog, colours |
| Dockerfile, compose, JSON and YAML schemas | completion and problems; schema name in the status bar for such files | same |
| Tables, documents, binary files | view switch of the tab | similar |
| Translation files | view switch of the tab | same idea |
| Print, PDF | File › Print…, File › Export | same |
| Query plan | console context menu › Explain Plan | same |
| Query history | console toolbar (`Ctrl+Alt+E`) | same |
| CSV into a table | table context menu › Import/Export › Import Data from File… | same |
| Compare databases | two data sources selected, `Ctrl+D` | same |
| Sample data | table context menu › Import/Export | none |
| Answers' history, mock server, load | gutter menu of the request in `.http`; Services | history is the same |
| Page of an API | view switch of a schema's tab; button of Endpoints; Tools › HTTP Client | OpenAPI preview, same place |
| Webhook receiver | Tools › HTTP Client; Services | none |
| TypeScript client | page of an API; Tools › HTTP Client | similar |
| Check before deployment | Code › Analyze Code; a tab of Inspect Code… | none |
| Browser reloads on save | template preview; address menu in the Run window; Services | reload on save, similar |
| From a text of the page to its template line | click in the template preview, the caret back | none |
| Schemas, routes, tests for a model | Generate (`Alt+Insert`) in the model | none |
| Show the site by a link | context menu of the address in the Run window | none |
| Usages of an environment variable | `Alt+F7`, `Ctrl+B` in `.env` | same |
| Inspections, their levels | Settings › Editor › Inspections; `Alt+Enter` on a finding | same |
| Complexity | inspection, off by default; hint above the function | inspection is the same |
| Values of a variable over time | Variables context menu; list and graph in a tab | none |
| Test from a crash | link under the traceback in the Run window | none |
| Value as Python code | Variables context menu, beside Copy as Expression | none |
| Call graph | header of the Profiler, a tab with the diagram | same (Call Graph tab) |
| Code of a log line | context menu of the line | none |
| Exceptions of libraries | Breakpoints window, "Ignore library files" | same, same name |
| Error snapshot | the exception's header in the Debug window; the file opens in a tab | none |
| Print without editing | Run menu; context menu of a breakpoint | similar (logging breakpoint, removed once hit) |
| Memory leaks | a tab of the Profiler | none |
| What changed since a test passed | under a failed test's report and in its context menu | none |
| Simplify nested conditions, values to Enum | `Alt+Enter` | first is the same |
| Tabs per branch | automatic; Settings › Version Control | same |
| Stop before a dangerous commit | Commit window, Before Commit | none |
| Undo a Git action | Git menu; notification after the action | none |
| Split a commit | Git › Uncommitted Changes › Split into Commits…; a commit's menu in the log › Split Commit… | none |
| A pull request in its own window | next to Checkout in Pull Requests; its copy also in Forgotten Work | none |
| Who knows this file | Git menu of the context menu of a file, a folder or the selected lines | none |
| Hot spots | Code › Analyze Code; a tab of Inspect Code | none |
| Draft of a pull request's description | a button over the description in the New Pull Request form | none |
| Forgotten work | Branches popup and Git menu; a line of Where you left off | none |
| What changed since yesterday | Where you left off; a filter of the Git log | none |
| Run when the project opens | Settings › Tools › Startup Tasks | same |
| Shortcut trainer | one balloon after the third click; can be switched off | none |
| One file without a project | the command line, Open With; the way to a project in its title bar | LightEdit |
| Untitled files | File; `Ctrl+S` names them | scratch files |
| Save as Administrator | banner over the file when a save is refused | a dialog at the save |
| File encoding with previews | click on the encoding in the status bar; File › File Properties; banner over a wrongly read file | same, without previews |
| Replace in Files: untick, one Undo | Find window; Edit › Find › Undo Replace in Files | a preview in the Find window |
| An archive as a folder | tab of the archive | a node in the Project tree |
| Recent actions | the beginning of Find Action; Repeat Last Action there | same start, no repeat |
| Clean Screenshot | Edit › Copy / Paste Special | none |
| Power Save Mode | File; System Settings › Power | File; automatic on battery is new |
| Requests of a running server | a row under the runs in Services; a button in the Run toolbar while the server is known | none |
| Repeat a request, also under the debugger | context menu of the request and its details | none |
| Refused input, path of a request | details of the request | none |
| SQL of a line | one text after the line; the click shows the request | none |
| Sign in as a user | the bar of the server's Requests | none |
| Build an executable | Tools › Build an Executable… | none |
| Release a version of a package | Tools › Release a Version… | none |
| What an update breaks | `Alt+Enter` at the note about a newer version; What Changes… in Python Packages; the result as a tab of Problems | none |
| Tests on several Pythons | `⋮` of the test tree | tox run configuration |
| Slow tests and fixtures | tab of the Profiler; `⋮` of the test tree | none |
| Coverage by folders | Coverage window; numbers in the Project window | same |
| A form for a script | `Alt+Enter` and ▶ menu of the script; Form… beside Parameters in Edit Configurations | none |
| Start everything together | Compound in Edit Configurations, field Wait for; the common log in the Run window; Docker Compose configuration | Compound; Docker Compose configuration |
| Fields of Django's models | completion and `Ctrl+B` in queries and templates; a weak warning in the editor | same |
| django-stubs | `Alt+Enter` on a finding they would answer | none |
| Comments for other type checkers | Settings › Editor › Inspections | none |
