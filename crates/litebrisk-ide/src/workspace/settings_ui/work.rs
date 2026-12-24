//! Settings › Version Control, Project, Build, Execution, Deployment, Languages & Frameworks
//! and Tools.

use super::super::{PopupKind, Workspace};
use super::page::{check, group, page, row, Control, Page};
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Window};
use i18n::{mark, tr};
use settings::DocstringFormat;

pub(super) const PAGES: &[Page] = &[
    page(
        "vcs",
        mark("Version Control"),
        0,
        &[
            group(
                "",
                &[
                    check("branch_tabs", mark("Each branch has its own open tabs"), mark("(they come back with the branch, at the same places)"), |s| &mut s.branch_tabs),
                    check("undo_link", mark("Offer to undo a Git action"), mark("(a link in the notification after it)"), |s| &mut s.undo_link),
                    check("team_news", mark("Show what others committed since my last work"), mark("(from what was fetched already)"), |s| &mut s.team_news),
                ],
            ),
            group(
                mark("Commit"),
                &[check("debug_code_notice", mark("Point out debugging code in a commit"), mark("(print(), breakpoint(), console.log() in the added lines)"), |s| {
                    &mut s.debug_code_notice
                })],
            ),
        ],
    ),
    page(
        "vcs.github",
        "GitHub",
        1,
        &[group(
            "",
            &[
                check("github_actions", mark("Show Actions"), mark("(runs of workflows: a tab beside Pull Requests, marks at commits)"), |s| &mut s.actions),
                check("github_issues", mark("Show Issues"), mark("(a tab beside Pull Requests, Tasks & Contexts)"), |s| &mut s.issues),
                row("issue_branch", mark("Branch of an issue"), Control::Text(|s| &mut s.issue_branch)).when(|s| s.issues).under(),
            ],
        )],
    ),
    page(PROJECT, mark("Project"), 0, &[]),
    page(
        "project.python",
        mark("Python Interpreter"),
        1,
        &[group(
            "",
            &[row(
                "python_interpreter",
                mark("Interpreter"),
                Control::Open {
                    value: |t, cx| t.interpreter(cx).map_or(tr("None").into(), |i| i.label(&t.root)),
                    button: mark("Change…"),
                    open: |t, _, cx| t.open_env_popup(PopupKind::Interpreters, cx),
                },
            )
            .words("environment venv conda uv poetry ssh docker packages")],
        )],
    ),
    Page { own: Some(project_structure), ..page("project.structure", mark("Project Structure"), 1, &[]) },
    page("build", mark("Build, Execution, Deployment"), 0, &[]),
    page(
        "build.run",
        mark("Run and Tests"),
        1,
        &[
            group(
                "",
                &[
                    check("run_help", mark("Offer help when a run fails"), mark("(install a missing module, free a port that is in use)"), |s| &mut s.run_help),
                    check("explain_errors", mark("Explain errors in plain words"), mark("(the likely cause of a traceback; built-in rules, nothing is sent)"), |s| {
                        &mut s.explain_errors
                    }),
                    check("server_links", mark("Offer to open a server in the browser"), mark("(when a run prints its address)"), |s| &mut s.server_links),
                    check("repeat_failure", mark("Offer to run again and stop at the failure"), mark("(after an exception in a Python run or test)"), |s| &mut s.repeat_failure),
                    check("thread_stacks", mark("Let running Python programs show their threads"), mark("(a small hook waits in the programs started here)"), |s| {
                        &mut s.thread_stacks
                    }),
                    check("crash_tests", mark("Offer a test after an exception"), mark("(keeps the arguments of the failed call with the run, without secrets)"), |s| {
                        &mut s.crash_tests
                    }),
                    check("server_requests", mark("List the requests of running servers"), mark("(FastAPI, Django, Flask: time, SQL and path of each, in Services)"), |s| {
                        &mut s.server_requests
                    })
                    .words("http sql queries n+1 middleware sign in"),
                ],
            ),
            group(
                mark("Tests"),
                &[
                    check("unreliable_tests", mark("Mark unreliable tests"), mark("(passed and failed on the same code lately)"), |s| &mut s.unreliable_tests).words("flaky"),
                    check("celebrate_tests", mark("Green wave when all tests pass"), mark("(once, over the test summary)"), |s| &mut s.celebrate_tests),
                ],
            ),
        ],
    ),
    page(
        "build.deployment",
        mark("Deployment"),
        1,
        &[group(
            "",
            &[row(
                "deployment",
                mark("Server"),
                Control::Open {
                    value: |t, _| t.deploy_config().map_or(tr("Not set up for this project").into(), |c| c.place()),
                    button: mark("Configure…"),
                    open: |t, w, cx| t.open_deploy_config(w, cx),
                },
            )
            .words("sftp ssh upload")],
        )],
    ),
    page("languages", mark("Languages & Frameworks"), 0, &[]),
    page(
        "languages.biome",
        "Biome",
        1,
        &[group(
            "",
            &[check("biome_everywhere", mark("Use Biome without biome.json"), mark("(its recommended rules for JS, TS, CSS, JSON)"), |s| &mut s.biome_everywhere)
                .words("javascript typescript eslint linter")],
        )],
    ),
    page(
        "languages.templates",
        mark("Template Languages"),
        1,
        &[group(
            "",
            &[check("template_preview", mark("Offer a preview"), mark("(Django and Jinja templates with sample data; for trusted projects)"), |s| &mut s.template_preview)],
        )],
    ),
    page("tools", mark("Tools"), 0, &[]),
    page(
        "tools.save",
        mark("Actions on Save"),
        1,
        &[group(
            "",
            &[
                check("reformat_on_save", mark("Reformat code"), mark("(ruff for Python; Biome, Prettier or Litebrisk IDE for the rest)"), |s| &mut s.reformat_on_save)
                    .words("format"),
                check("optimize_imports_on_save", mark("Optimize imports"), mark("(ruff: unused, sorted)"), |s| &mut s.optimize_imports_on_save),
            ],
        )],
    ),
    page(
        "tools.python",
        mark("Python Integrated Tools"),
        1,
        &[group(
            "",
            &[row(
                "docstring_format",
                mark("Docstrings"),
                Control::Choice {
                    names: || {
                        let name = |f: &DocstringFormat| match f {
                            DocstringFormat::Auto => tr("The project's"),
                            DocstringFormat::Google => "Google",
                            DocstringFormat::Numpy => "NumPy",
                            DocstringFormat::Rest => "reStructuredText",
                            DocstringFormat::Epytext => "Epytext",
                            DocstringFormat::Plain => tr("Plain"),
                        };
                        DocstringFormat::ALL.iter().map(|f| name(f).into()).collect()
                    },
                    at: |s| DocstringFormat::ALL.iter().position(|f| *f == s.docstring_format).unwrap_or(0),
                    set: |s, i| s.docstring_format = DocstringFormat::ALL[i],
                },
            )],
        )],
    ),
    page(
        "tools.database",
        mark("Database"),
        1,
        &[
            group(
                "",
                &[
                    check("db_history", mark("Keep a history of queries"), mark("(on this computer, without passwords and hidden secrets)"), |s| &mut s.db_history).words("sql"),
                    check("db_console_bar", mark("Buttons in query consoles"), mark("(run, explain, history)"), |s| &mut s.db_console_bar).words("sql"),
                ],
            ),
            group(
                mark("Migrations"),
                &[check("migrations", mark("Show migrations in Services"), mark("(Alembic and Django)"), |s| &mut s.migrations)],
            ),
        ],
    ),
    page(
        "tools.plots",
        mark("Python Plots"),
        1,
        &[group("", &[check("python_plots", mark("Show plots in tool window"), mark("(matplotlib figures of runs and debug sessions)"), |s| &mut s.python_plots)])],
    ),
    page(
        "tools.startup",
        mark("Startup Tasks"),
        1,
        &[group("", &[row("startup_tasks", mark("On open, run"), Control::StartupTasks).words("run configurations autostart")])],
    ),
];

/// The page that carries the project's name.
pub(super) const PROJECT: &str = "project";

/// The folders marked as roots or left out, as Mark Directory as set them.
fn project_structure(this: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>) -> AnyElement {
    let s = &this.tree.structure;
    let part = |title: &'static str, dirs: &[String]| {
        let shown = |d: &String| if d.is_empty() { tr("the project folder").to_string() } else { d.clone() };
        let list: Vec<_> = dirs.iter().map(|d| div().child(shown(d))).collect();
        div()
            .flex()
            .gap(px(12.))
            .child(div().w(ui_px(super::LABEL_W)).flex_shrink_0().text_color(Theme::text_muted()).child(tr(title)))
            .child(div().flex_1().min_w_0().when(list.is_empty(), |d| d.text_color(Theme::text_dim()).child(tr("None"))).children(list))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(part(mark("Sources Root"), &s.sources))
        .child(part(mark("Test Sources Root"), &s.tests))
        .child(part(mark("Excluded"), &s.excluded))
        .child(div().pt(px(6.)).text_color(Theme::text_dim()).child(tr("To mark a folder, right-click it in the Project window and choose Mark Directory as.")))
        .into_any_element()
}
