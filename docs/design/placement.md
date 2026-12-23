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
   GitLab entry on a GitHub remote. An entry that usually works but not now is greyed out, with
   the reason in its tooltip.
6. **A view of a file is a switch of its tab**, in the top-right corner of the editor, as in
   Markdown: Text, Split, Table, Preview. It is there only for files that have another view.
7. **The IDE speaks first at most once.** One balloon at a time, never over the code being
   typed, with "Don't ask again". What can wait goes to an empty editor area or a `⋮` menu.
8. **Hints in the code stay quiet.** One hint at the end of a line: a problem wins over a test
   result, that over a value, that over a time, that over blame. Muted color, details on hover.
9. **Settings** are on the page where PyCharm has them, otherwise next to their relatives. One
   switch per feature, not one per detail.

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
| Theme from a picture | Settings › Appearance › Theme, last entry of the list | same page |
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
| Upgrade to a newer Python | Code › Inspect Code…, with Fix All; `Alt+Enter` | similar |
| Issues | Tools › Tasks & Contexts › Open Task…; the list next to Pull Requests | same start |
| GitHub Actions | its own tab next to Pull Requests; a mark at the commit in the log and in the branch widget | none |
| Code tours | Project tree and View › Tool Windows, only with `.tours` | none |
| Private notes | bookmarks with a description, Bookmarks window | same |
| Template with data | view switch of the tab | none |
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
| Show the site by a link | context menu of the address in the Run window | none |
| Usages of an environment variable | `Alt+F7`, `Ctrl+B` in `.env` | same |
| Inspections, their levels | Settings › Editor › Inspections; `Alt+Enter` on a finding | same |
| Complexity | inspection, off by default; hint above the function | inspection is the same |
| Simplify nested conditions, values to Enum | `Alt+Enter` | first is the same |
| Tabs per branch | automatic; Settings › Version Control | same |
| Stop before a dangerous commit | Commit window, Before Commit | none |
| Undo a Git action | Git menu; notification after the action | none |
| What changed since yesterday | Where you left off; a filter of the Git log | none |
| Run when the project opens | Settings › Tools › Startup Tasks | same |
| Shortcut trainer | one balloon after the third click; can be switched off | none |
