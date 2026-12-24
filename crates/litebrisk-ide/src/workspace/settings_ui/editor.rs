//! Settings › Editor.

use super::page::{check, group, page, row, Control, Page};
use i18n::{mark, tr};
use settings::{LineProblems, MapWidth, VimEscape};

pub(super) const PAGES: &[Page] = &[
    page("editor", mark("Editor"), 0, &[]),
    page(
        "editor.general",
        mark("General"),
        1,
        &[
            group(
                mark("Scrolling"),
                &[
                    check("smooth_scrolling", mark("Enable smooth scrolling"), "", |s| &mut s.smooth_scrolling),
                    check("sticky_lines", mark("Show sticky lines"), mark("(enclosing class and def headers stay on top)"), |s| &mut s.sticky_lines),
                    row(
                        "scrollbar",
                        mark("Scrollbar"),
                        Control::Choice { names: || vec![tr("Bar").into(), tr("Map").into()], at: |s| s.scrollbar_map as usize, set: |s, i| s.scrollbar_map = i == 1 },
                    )
                    .words("minimap"),
                    row(
                        "scrollbar_map_width",
                        mark("Map width"),
                        Control::Choice {
                            names: || {
                                let name = |w: &MapWidth| match w {
                                    MapWidth::Narrow => tr("Narrow"),
                                    MapWidth::Medium => tr("Medium"),
                                    MapWidth::Wide => tr("Wide"),
                                };
                                MapWidth::ALL.iter().map(|w| name(w).into()).collect()
                            },
                            at: |s| MapWidth::ALL.iter().position(|w| *w == s.scrollbar_map_width).unwrap_or(0),
                            set: |s, i| s.scrollbar_map_width = MapWidth::ALL[i],
                        },
                    )
                    .when(|s| s.scrollbar_map)
                    .under(),
                ],
            ),
            group(
                mark("Caret"),
                &[
                    check("caret_blinking", mark("Caret blinking"), "", |s| &mut s.caret_blinking),
                    check("smooth_caret", mark("Smooth caret movement"), mark("(the caret slides to its new place)"), |s| &mut s.smooth_caret),
                ],
            ),
            group(
                mark("Soft wraps"),
                &[
                    row("soft_wrap_files", mark("Soft-wrap files"), Control::Text(|s| &mut s.soft_wrap_files)).words("word wrap long lines"),
                    check("soft_wrap_indent", mark("Use original line's indent for wrapped parts"), "", |s| &mut s.soft_wrap_indent),
                    row(
                        "soft_wrap_extra_indent",
                        mark("Additional shift"),
                        Control::Stepper {
                            show: |s| s.soft_wrap_extra_indent.to_string(),
                            step: |s, d| s.soft_wrap_extra_indent = (s.soft_wrap_extra_indent as f32 + d).clamp(0., 16.) as u32,
                        },
                    )
                    .under(),
                ],
            ),
        ],
    ),
    page(
        "editor.appearance",
        mark("Appearance"),
        2,
        &[
            group(
                "",
                &[
                    check("show_whitespaces", mark("Show whitespaces"), mark("(· for spaces, → for tabs)"), |s| &mut s.show_whitespaces),
                    check("focus_mode", mark("Focus mode"), mark("(everything but the function or class around the caret is dimmed)"), |s| &mut s.focus_mode),
                    check("rainbow_brackets", mark("Color brackets by nesting depth"), "", |s| &mut s.rainbow_brackets).words("rainbow"),
                    check("comment_marks", mark("Color marked comments"), mark("(that begin with !, ?, TODO or FIXME)"), |s| &mut s.comment_marks),
                    check("color_swatches", mark("Show a swatch by color literals"), mark("(a click opens the color picker)"), |s| &mut s.color_swatches),
                    check("hide_secrets", mark("Hide secrets"), mark("(API keys, tokens and passwords are blurred until the caret moves into them)"), |s| {
                        &mut s.hide_secrets
                    }),
                ],
            ),
            group(
                mark("After the line"),
                &[
                    row(
                        "line_problems",
                        mark("Inline problems"),
                        Control::Choice {
                            names: || {
                                let name = |l: &LineProblems| match l {
                                    LineProblems::Off => tr("Off"),
                                    LineProblems::Caret => tr("Caret line only"),
                                    LineProblems::All => tr("All lines"),
                                };
                                LineProblems::ALL.iter().map(|l| name(l).into()).collect()
                            },
                            at: |s| LineProblems::ALL.iter().position(|l| *l == s.line_problems).unwrap_or(0),
                            set: |s, i| s.line_problems = LineProblems::ALL[i],
                        },
                    )
                    .words("error lens"),
                    check("test_failures", mark("Show why a test failed"), mark("(after the line it failed on)"), |s| &mut s.test_failures),
                    check("line_blame", mark("Show the author of the caret line"), mark("(who changed it last, when and why, from Git)"), |s| &mut s.line_blame)
                        .words("blame annotate"),
                    check("bookmark_notes", mark("Show the description of a bookmark"), mark("(its first line; the rest is in the Bookmarks window)"), |s| {
                        &mut s.bookmark_notes
                    }),
                    check("profile_hints", mark("Show the time of functions after Profile"), mark("(at their definitions, until the code changes)"), |s| &mut s.profile_hints),
                ],
            ),
        ],
    ),
    page(
        "editor.tabs",
        mark("Editor Tabs"),
        2,
        &[group(
            "",
            &[
                row(
                    "tab_rows",
                    mark("Show tabs in"),
                    Control::Choice { names: || vec![tr("One row").into(), tr("Multiple rows").into()], at: |s| s.tab_rows as usize, set: |s, i| s.tab_rows = i == 1 },
                ),
                row(
                    "tab_limit",
                    mark("Tab limit"),
                    Control::Stepper { show: |s| s.tab_limit.to_string(), step: |s, d| s.tab_limit = (s.tab_limit as f32 + d).clamp(1., 100.) as u32 },
                ),
            ],
        )],
    ),
    page(
        "editor.code",
        mark("Code Editing"),
        1,
        &[group(
            "",
            &[
                check(
                    "sql_in_strings",
                    mark("Treat queries in Python strings as SQL"),
                    mark("(colors, completion and Run Query in Alt+Enter)"),
                    |s| &mut s.sql_in_strings,
                )
                .words("language injection"),
                check(
                    "drop_data_code",
                    mark("Offer code that reads a dropped data file"),
                    mark("(CSV, JSON, Excel, SQLite and others, in Python files)"),
                    |s| &mut s.drop_data_code,
                ),
                check("code_tours", mark("Show code tours"), mark("(walks through the code in .tours, a step per place)"), |s| &mut s.code_tours),
            ],
        )],
    ),
    page(
        "editor.font",
        mark("Font"),
        1,
        &[group(
            "",
            &[
                row("editor_font", mark("Font"), Control::Fonts).words("typeface monospace ligatures"),
                row("font_size", mark("Size"), Control::Stepper { show: |s| s.font_size.to_string(), step: |s, d| s.font_size += d }).words("font zoom"),
                row("line_spacing", mark("Line spacing"), Control::Stepper { show: |s| format!("{:.1}", s.line_spacing), step: |s, d| s.line_spacing += d * 0.1 })
                    .words("line height"),
                row("font_preview", "", Control::FontPreview),
            ],
        )],
    ),
    page(
        "editor.colors",
        mark("Color Scheme"),
        1,
        &[group(
            "",
            &[row(
                "color_scheme",
                mark("Editor colors"),
                Control::Open {
                    value: |_, _| tr("They come with the theme").into(),
                    button: mark("Choose Theme"),
                    open: |t, w, cx| t.settings_show_row("theme", w, cx),
                },
            )],
        )],
    ),
    page("editor.style", mark("Code Style"), 1, &[]),
    page(
        "editor.style.python",
        "Python",
        2,
        &[group(
            mark("Comment code"),
            &[
                check("line_comment_first_column", mark("Line comment at first column"), "", |s| &mut s.line_comment_first_column),
                check("line_comment_space", mark("Add a space at line comment start"), "", |s| &mut s.line_comment_space),
            ],
        )],
    ),
    page(
        "editor.inspections",
        mark("Inspections"),
        1,
        &[group(
            "",
            &[
                row(
                    "inspections",
                    "Python",
                    Control::Open { value: |t, _| t.inspections_summary(), button: mark("Configure…"), open: |t, w, cx| t.open_inspections(w, cx) },
                )
                .words("ruff ty rules level weak warning error"),
                check(
                    "env_names",
                    mark("Check names against .env files"),
                    mark("(completion, Go to Declaration, a warning; grey for names in a .env file that nothing reads)"),
                    |s| &mut s.env_names,
                )
                .words("environment variables"),
                check(
                    "config_files",
                    mark("Check configuration files"),
                    mark("(Dockerfile, compose, GitHub workflows, pyproject.toml, package.json, files with a $schema)"),
                    |s| &mut s.config_files,
                ),
                check("docstring_params", mark("Mark parameters that do not match the docstring"), mark("(documented ones that are gone, and ones left out)"), |s| {
                    &mut s.docstring_params
                }),
                check(
                    "type_ignores",
                    mark("Respect comments for other type checkers"),
                    mark("(# type: ignore[code], # pyright: ignore, # mypy: ignore-errors: such lines show no problem from ty)"),
                    |s| &mut s.type_ignores,
                )
                .words("mypy pyright suppress"),
                check("notebook_problems", mark("Check the code of notebook cells"), mark("(problems from ty and Ruff, as in Python files)"), |s| &mut s.notebook_problems)
                    .words("jupyter"),
                check(
                    "vulnerable_packages",
                    mark("Look for known vulnerabilities"),
                    mark("(sends the names and versions of the project's packages to osv.dev)"),
                    |s| &mut s.vulnerable_packages,
                )
                .words("security dependencies packages"),
            ],
        )],
    ),
    page(
        "editor.types",
        mark("File Types"),
        1,
        &[
            group(
                mark("Data files"),
                &[
                    check("log_view", mark("Log view for log files"), mark("(levels in color, filters, following new lines)"), |s| &mut s.log_view),
                    check("format_offer", mark("Offer to format JSON that is on one line"), "", |s| &mut s.format_offer),
                    check("csv_colors", mark("Color the columns"), mark("(each column of a CSV or TSV file in its own color)"), |s| &mut s.csv_colors),
                    check("documents_in_tabs", mark("Open documents in a tab"), mark("(Excel, Word, PowerPoint, OpenDocument, RTF, Parquet)"), |s| &mut s.documents_in_tabs),
                    check("translations_table", mark("Offer a table of all languages"), mark("(gettext, JSON, YAML, ARB, .properties)"), |s| &mut s.translations_table)
                        .words("translations i18n"),
                    check("openapi_mark", mark("Show an icon that makes requests in OpenAPI schemas"), mark("(in the gutter of JSON and YAML files)"), |s| &mut s.openapi_mark)
                        .words("swagger http"),
                ],
            ),
            group(
                "Markdown",
                &[
                    check("mermaid_diagrams", mark("Draw Mermaid diagrams"), mark("(in the Markdown preview; off: their source)"), |s| &mut s.mermaid_diagrams),
                    check("markdown_tables", mark("Help with tables"), mark("(Tab and Enter move between cells, columns are lined up and have handles)"), |s| {
                        &mut s.markdown_tables
                    }),
                    check("doc_commands", mark("Show run marks on shell commands"), mark("(in the code blocks of a README; nothing runs before you click)"), |s| {
                        &mut s.doc_commands
                    }),
                ],
            ),
        ],
    ),
    page(
        "editor.hints",
        mark("Inlay Hints"),
        1,
        &[
            group(
                "",
                &[
                    check("inlay_hints", mark("Show inlay hints"), mark("(inferred types, parameter names)"), |s| &mut s.inlay_hints),
                    check("cron_hints", mark("Say cron expressions in words"), mark("(with the next run when the mouse is over it)"), |s| &mut s.cron_hints).words("schedule"),
                    check("package_versions", mark("Show newer package versions"), mark("(asks the package index about them)"), |s| &mut s.package_versions)
                        .words("dependencies requirements pypi"),
                ],
            ),
            group(
                "Code Vision",
                &[
                    check("code_vision_usages", mark("Show usages"), mark("(\u{201c}N usages\u{201d} above Python definitions)"), |s| &mut s.code_vision_usages),
                    check("complexity_hints", mark("Mark complex functions"), "", |s| &mut s.complexity_hints),
                    row(
                        "complexity_limit",
                        mark("Cognitive complexity over"),
                        Control::Stepper {
                            show: |s| s.complexity_limit.to_string(),
                            step: |s, d| s.complexity_limit = (s.complexity_limit as f32 + d).clamp(1., 200.) as u32,
                        },
                    )
                    .when(|s| s.complexity_hints)
                    .under(),
                ],
            ),
        ],
    ),
    page(
        "editor.spelling",
        mark("Natural Languages"),
        1,
        &[group(
            "",
            &[check("spell_check", mark("Check spelling"), mark("(comments and strings, with the system's dictionaries)"), |s| &mut s.spell_check).words("typos proofreading")],
        )],
    ),
    page(
        "editor.vim",
        "Vim",
        1,
        &[group(
            "",
            &[
                check("vim_mode", mark("Vim mode"), mark("(the keys of Vim in code editors)"), |s| &mut s.vim_mode),
                row(
                    "vim_escape",
                    mark("Leave insert mode"),
                    Control::Choice {
                        names: || {
                            let name = |e: &VimEscape| if *e == VimEscape::Off { "Esc".to_string() } else { format!("Esc, {}", e.as_str()) };
                            VimEscape::ALL.iter().map(name).collect()
                        },
                        at: |s| VimEscape::ALL.iter().position(|e| *e == s.vim_escape).unwrap_or(0),
                        set: |s, i| s.vim_escape = VimEscape::ALL[i],
                    },
                )
                .when(|s| s.vim_mode)
                .under(),
                check("vim_relative_numbers", mark("Relative line numbers"), "", |s| &mut s.vim_relative_numbers).when(|s| s.vim_mode).under(),
                check("vim_clipboard", mark("Yank and put with the system clipboard"), mark("(off: \u{201c}+y and \u{201c}+p do)"), |s| &mut s.vim_clipboard)
                    .when(|s| s.vim_mode)
                    .under(),
                check(
                    "vim_ctrl_keys",
                    mark("Vim shortcuts with Ctrl"),
                    mark("(in normal and visual mode Ctrl+A B D E F I O R U V W X Y ] are Vim's)"),
                    |s| &mut s.vim_ctrl_keys,
                )
                .when(|s| s.vim_mode)
                .under(),
            ],
        )],
    ),
];
