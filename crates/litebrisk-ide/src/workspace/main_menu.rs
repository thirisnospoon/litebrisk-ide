//! The main menu (☰ in the title bar). `MENUS` lays it out, by hand: the menus of an IDE are
//! learned by heart, so an entry stands where people look for it, and what needs a certain
//! project or file is there only with it. An action without a place of its own is in
//! `NOT_IN_MENUS`, with the place it has instead; everything is in Find Action. Labels go
//! through `i18n::tr`.

use super::menu_ui::Entry;
use super::Workspace;
use gpui::{App, Context, PathPromptOptions, Window};
use i18n::{mark, tr};
use keymap::Action;
use std::rc::Rc;
use Action as A;

/// A row of the main menu.
enum Row {
    Do(Action),
    /// An action under a shorter name than its own, which its submenu makes clear.
    Named(&'static str, Action),
    /// A submenu; it is left out when none of its rows is shown.
    Sub(&'static str, &'static [Row]),
    Line,
    Made(Made),
}

/// What is made for the project.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Made {
    RecentProjects,
    Exit,
    ToolWindows,
    Modes,
    ToolButtons,
    Layouts,
    Deployment,
    CreateRepository,
}

use Row::{Do, Line, Made as M, Named, Sub};

/// A part of the main menu that the editor's context menu has too.
#[derive(Clone, Copy)]
pub(super) enum Part {
    Folding,
    Refactor,
}

struct Menu {
    name: &'static str,
    /// The editor gets the focus first, so its actions apply to it.
    editor: bool,
    rows: &'static [Row],
}

const FOLDING: &[Row] = &[Do(A::ExpandRegion), Do(A::CollapseRegion), Line, Do(A::ExpandAll), Do(A::CollapseAll)];

const REFACTOR: &[Row] = &[
    Do(A::RefactorThis),
    Line,
    Do(A::Rename),
    Do(A::ChangeSignature),
    Line,
    Sub(
        mark("Extract/Introduce"),
        &[Do(A::ExtractVariable), Do(A::ExtractConstant), Do(A::IntroduceField), Do(A::IntroduceParameter), Line, Do(A::ExtractMethod), Do(A::ExtractSuperclass)],
    ),
    Do(A::Inline),
    Line,
    Do(A::Move),
    Do(A::CopyClass),
    Do(A::SafeDelete),
    Line,
    Do(A::PullMembersUp),
    Do(A::PushMembersDown),
    Line,
    Do(A::ConvertToPackage),
    Do(A::ConvertToModule),
];

/// Kept short enough for a 13" screen: about twenty rows a menu.
const MENUS: &[Menu] = &[
    Menu {
        name: mark("File"),
        editor: false,
        rows: &[
            Do(A::NewProject),
            Do(A::NewElement),
            Do(A::NewScratchFile),
            Do(A::NewUntitled),
            Line,
            Do(A::OpenProject),
            Do(A::OpenFile),
            Do(A::GetFromVcs),
            M(Made::RecentProjects),
            Line,
            Do(A::Settings),
            Do(A::ProjectStructure),
            Sub(mark("Manage IDE Settings"), &[Do(A::ExportSettings), Do(A::ImportSettings)]),
            Line,
            Sub(mark("Local History"), &[Named(mark("Show History"), A::ShowLocalHistory), Named(mark("Show Time Line"), A::ShowTimeLine), Named(mark("Put Label…"), A::PutLabel)]),
            Do(A::SaveAll),
            Do(A::SaveAs),
            Do(A::ReloadFromDisk),
            Sub(mark("File Properties"), &[Do(A::FileEncoding)]),
            Do(A::PowerSaveMode),
            Line,
            Sub(mark("Export"), &[Named(mark("To HTML…"), A::ExportToHtml), Named(mark("To PDF…"), A::ExportToPdf)]),
            Sub(
                mark("Export Notebook To"),
                &[Named(mark("HTML…"), A::ExportNotebookToHtml), Named(mark("Markdown…"), A::ExportNotebookToMarkdown), Named(mark("Python File…"), A::ExportNotebookToPython)],
            ),
            Do(A::Print),
            Line,
            M(Made::Exit),
        ],
    },
    Menu {
        name: mark("Edit"),
        editor: true,
        rows: &[
            Do(A::Undo),
            Do(A::Redo),
            Line,
            Do(A::Cut),
            Do(A::Copy),
            Do(A::CopyPath),
            Do(A::Paste),
            Do(A::PasteFromHistory),
            Sub(mark("Copy / Paste Special"), &[Do(A::CopyCodeAsPicture), Do(A::CleanScreenshot), Do(A::CopyDataPath), Do(A::PasteJsonAsClasses)]),
            Line,
            Sub(
                mark("Find"),
                &[
                    Do(A::Find),
                    Do(A::Replace),
                    Do(A::FindNext),
                    Do(A::FindPrevious),
                    Line,
                    Do(A::FindInFiles),
                    Do(A::ReplaceInFiles),
                    Do(A::UndoReplaceInFiles),
                    Do(A::SearchStructurally),
                    Do(A::ReplaceStructurally),
                    Line,
                    Do(A::FindUsages),
                    Do(A::ShowUsages),
                ],
            ),
            Line,
            Do(A::ToggleColumnSelectionMode),
            Do(A::SelectAll),
            Do(A::ExtendSelection),
            Do(A::ShrinkSelection),
            Sub(
                mark("Carets and Occurrences"),
                &[Do(A::AddCaretNextOccurrence), Do(A::UnselectOccurrence), Do(A::SelectAllOccurrences), Line, Do(A::CloneCaretAbove), Do(A::CloneCaretBelow)],
            ),
            Line,
            Do(A::DuplicateLine),
            Do(A::DeleteLine),
            Do(A::JoinLines),
            Do(A::ToggleCase),
            Sub(
                mark("Lines"),
                &[
                    Do(A::SortLinesAscending),
                    Do(A::SortLinesDescending),
                    Do(A::SortLinesIgnoreCase),
                    Do(A::SortLinesNumeric),
                    Do(A::SortLinesByLength),
                    Line,
                    Do(A::RemoveDuplicateLines),
                    Do(A::RemoveDuplicateLinesSorted),
                    Do(A::RemoveEmptyLines),
                    Do(A::TrimTrailingWhitespace),
                    Do(A::ReverseLines),
                    Do(A::ShuffleLines),
                    Line,
                    Do(A::KeepMatchingLines),
                    Do(A::DeleteMatchingLines),
                ],
            ),
            Do(A::InsertSequence),
            Do(A::ConvertSelection),
            Do(A::ConvertDataFormat),
        ],
    },
    Menu {
        name: mark("View"),
        editor: false,
        rows: &[
            Sub(mark("Tool Windows"), &[M(Made::ToolWindows)]),
            Sub(
                mark("Appearance"),
                &[
                    M(Made::Modes),
                    Line,
                    M(Made::ToolButtons),
                    Do(A::MemoryUse),
                    Do(A::ToggleShownShortcuts),
                    Line,
                    Do(A::ZoomInIde),
                    Do(A::ZoomOutIde),
                    Do(A::ResetIdeZoom),
                ],
            ),
            Sub(
                mark("Active Editor"),
                &[
                    Do(A::ToggleDataTree),
                    Do(A::ToggleCsvTable),
                    Do(A::ToggleLogView),
                    Do(A::ToggleTranslationsTable),
                    Do(A::ToggleTemplatePreview),
                    Do(A::MarkdownTableActions),
                    Line,
                    Do(A::ToggleSoftWrap),
                    Do(A::ShowWhitespaces),
                    Do(A::ToggleVimMode),
                    Do(A::ToggleFocusMode),
                    Line,
                    Do(A::IncreaseFontSize),
                    Do(A::DecreaseFontSize),
                    Do(A::ResetFontSize),
                ],
            ),
            Line,
            Do(A::QuickDefinition),
            Do(A::QuickDocumentation),
            Do(A::ParameterInfo),
            Do(A::TypeInfo),
            Line,
            Do(A::RecentFiles),
            Do(A::RecentLocations),
            Line,
            Do(A::CompareFiles),
            Do(A::CompareTables),
            Do(A::CompareFolders),
            Do(A::CompareWithClipboard),
            Line,
            Do(A::QuickSwitchTheme),
        ],
    },
    Menu {
        name: mark("Navigate"),
        editor: false,
        rows: &[
            Do(A::NavigateBack),
            Do(A::NavigateForward),
            Line,
            Do(A::SearchEverywhere),
            Do(A::GotoClass),
            Do(A::GotoFile),
            Do(A::GotoSymbol),
            Line,
            Do(A::GotoDeclaration),
            Do(A::GotoImplementation),
            Do(A::GotoTypeDeclaration),
            Do(A::GotoSuperMethod),
            Do(A::GotoRelated),
            Do(A::GotoTest),
            Line,
            Do(A::FileStructurePopup),
            Do(A::TypeHierarchy),
            Do(A::CallHierarchy),
            Do(A::SelectIn),
            Sub(
                mark("Bookmarks"),
                &[
                    Do(A::ToggleBookmark),
                    Do(A::ToggleBookmarkWithMnemonic),
                    Do(A::EditBookmark),
                    Do(A::RestoreBookmark),
                    Line,
                    Do(A::ShowBookmarks),
                    Do(A::ExportBookmarks),
                ],
            ),
            Line,
            Sub(
                mark("In This File"),
                &[
                    Do(A::GotoLine),
                    Do(A::LastEditLocation),
                    Line,
                    Do(A::NextError),
                    Do(A::PreviousError),
                    Line,
                    Do(A::NextMethod),
                    Do(A::PreviousMethod),
                ],
            ),
        ],
    },
    Menu {
        name: mark("Code"),
        editor: true,
        rows: &[
            Do(A::OverrideMethods),
            Do(A::ImplementMethods),
            Do(A::Generate),
            Line,
            Do(A::ShowIntentionActions),
            Sub(mark("Code Completion"), &[Do(A::CodeCompletion), Do(A::SmartCompletion), Do(A::CompleteStatement)]),
            Do(A::InsertLiveTemplate),
            Do(A::SurroundWith),
            Do(A::Unwrap),
            Sub(mark("Folding"), FOLDING),
            Line,
            Do(A::CommentLine),
            Do(A::CommentBlock),
            Do(A::ReformatCode),
            Do(A::OptimizeImports),
            Sub(mark("Move"), &[Do(A::MoveStatementUp), Do(A::MoveStatementDown), Line, Do(A::MoveLineUp), Do(A::MoveLineDown)]),
            Line,
            Do(A::InspectCode),
            Do(A::CodeCleanup),
            Sub(
                mark("Analyze Code"),
                &[
                    Do(A::LocateDuplicates),
                    Do(A::FindUnusedCode),
                    Do(A::TypeCoverage),
                    Do(A::CodeComplexity),
                    Do(A::HotSpots),
                    Do(A::ImportCycles),
                    Do(A::UpgradePython),
                    Do(A::CheckDeployment),
                    Line,
                    Do(A::VulnerableDependencies),
                    Do(A::SlowImports),
                    Do(A::FindMemoryLeaks),
                ],
            ),
            Do(A::AnalyzeStackTrace),
        ],
    },
    Menu {
        name: mark("Refactor"),
        editor: true,
        rows: REFACTOR,
    },
    Menu {
        name: mark("Run"),
        editor: false,
        rows: &[
            Do(A::Run),
            Do(A::Debug),
            Do(A::RunWithCoverage),
            Do(A::Profile),
            Line,
            Do(A::SelectRunConfiguration),
            Do(A::RunContext),
            Do(A::DebugContext),
            Do(A::RunAnything),
            Do(A::TestChanges),
            Do(A::EditRunConfigurations),
            Do(A::AttachToProcess),
            Line,
            Do(A::Stop),
            Do(A::Rerun),
            Do(A::RepeatFailure),
            Line,
            Sub(
                mark("Debugging Actions"),
                &[
                    Do(A::StepOver),
                    Do(A::ForceStepOver),
                    Do(A::StepInto),
                    Do(A::SmartStepInto),
                    Do(A::StepIntoMyCode),
                    Do(A::StepOut),
                    Do(A::RunToCursor),
                    Do(A::ForceRunToCursor),
                    Do(A::SetNextStatement),
                    Line,
                    Do(A::Resume),
                    Do(A::PauseProgram),
                    Do(A::RerunDebug),
                    Do(A::StopAllDebugSessions),
                    Line,
                    Do(A::EvaluateExpression),
                    Do(A::AddToWatches),
                    Do(A::ShowLineValue),
                    Do(A::ShowChainSteps),
                ],
            ),
            Line,
            Do(A::ToggleBreakpoint),
            Do(A::PrintUntilEnd),
            Do(A::ViewBreakpoints),
            Do(A::MuteBreakpoints),
        ],
    },
    Menu {
        name: mark("Git"),
        editor: false,
        rows: &[
            M(Made::CreateRepository),
            Do(A::ContinueRebase),
            Do(A::SkipRebaseCommit),
            Do(A::AbortRebase),
            Do(A::ResolveConflicts),
            Line,
            Do(A::Commit),
            Do(A::Push),
            Do(A::UpdateProject),
            Do(A::Fetch),
            Line,
            Do(A::Branches),
            Do(A::Worktrees),
            Do(A::ForgottenWork),
            Do(A::UndoGitAction),
            Line,
            Sub(mark("Current File"), &[Do(A::ShowDiff), Do(A::CompareWithBranch), Line, Do(A::ShowFileHistory), Do(A::Annotate), Do(A::WhoKnows)]),
            Sub(mark("Uncommitted Changes"), &[Do(A::SplitChanges), Line, Do(A::ShelveChanges), Do(A::UnshelveChanges), Line, Do(A::StashChanges), Do(A::UnstashChanges), Line, Do(A::RollbackChanges)]),
            Sub(mark("Patch"), &[Do(A::CreatePatch), Do(A::ApplyPatch)]),
            Sub(mark("Git Hooks"), &[Do(A::RunGitHooks), Do(A::InstallGitHooks)]),
            Sub("GitHub", &[Do(A::CreatePullRequest), Do(A::ViewPullRequests), Do(A::ViewActions), Line, Do(A::CopyGitHubLink)]),
            Line,
            Do(A::FindBrokenCommit),
            Do(A::OthersCommits),
            Do(A::VcsQuickList),
        ],
    },
    Menu {
        name: mark("Tools"),
        editor: false,
        rows: &[
            Sub(mark("Tasks & Contexts"), &[Do(A::OpenTask), Do(A::CreateIssue), Do(A::ViewIssues)]),
            Sub(mark("Code Tours"), &[Do(A::NewTour), Do(A::AddTourStep), Line, Do(A::TourNext), Do(A::TourBack), Do(A::EndTour)]),
            M(Made::Deployment),
            Sub(mark("Migrations"), &[Do(A::ShowMigrations), Do(A::AlembicTask), Do(A::ManageTask)]),
            Sub(
                mark("HTTP Client"),
                &[
                    Do(A::RunAllHttpRequests),
                    Do(A::RequestAnswers),
                    Do(A::CheckUnderLoad),
                    Line,
                    Do(A::ApiPage),
                    Do(A::RequestsFromOpenApi),
                    Do(A::GenerateTsClient),
                    Do(A::UpdateTsClient),
                    Line,
                    Do(A::StartMockServer),
                    Do(A::ReceiveWebhooks),
                ],
            ),
            Line,
            Do(A::TogglePythonConsole),
            Do(A::RunCell),
            Do(A::ExecuteSelection),
            Line,
            Do(A::TogglePythonPackages),
            Do(A::CheckRequirements),
            Do(A::SyncPythonEnvironment),
            Do(A::SetUpProject),
            Line,
            Do(A::BuildExecutable),
            Do(A::ReleaseVersion),
        ],
    },
    Menu {
        name: mark("Window"),
        editor: false,
        rows: &[
            Sub(mark("Layouts"), &[M(Made::Layouts)]),
            Line,
            Sub(mark("Active Tool Window"), &[Do(A::HideActiveToolWindow), Do(A::HideAllToolWindows), Do(A::FocusEditor)]),
            Sub(
                mark("Editor Tabs"),
                &[
                    Do(A::NextTab),
                    Do(A::PreviousTab),
                    Do(A::PinTab),
                    Line,
                    Do(A::CloseTab),
                    Do(A::CloseOtherTabs),
                    Do(A::CloseAllTabs),
                    Do(A::CloseTabsToLeft),
                    Do(A::CloseTabsToRight),
                    Do(A::ReopenClosedTab),
                    Line,
                    Do(A::SplitVertically),
                    Do(A::SplitHorizontally),
                    Do(A::Unsplit),
                    Do(A::MoveToOppositeGroup),
                    Do(A::NextSplitter),
                ],
            ),
        ],
    },
    Menu {
        name: mark("Help"),
        editor: false,
        rows: &[
            Do(A::FindAction),
            Do(A::Keymap),
            Line,
            Do(A::MyProductivity),
            Do(A::FirstRunSetup),
            Line,
            Do(A::WhatsNew),
            Do(A::SupportProject),
            Do(A::CheckForUpdates),
            Do(A::About),
        ],
    },
];

/// The actions that no menu lists, by where they are instead (besides Find Action).
#[cfg(test)]
const NOT_IN_MENUS: &[(&str, &[Action])] = &[
    (
        "keys",
        &[
            A::MainMenu,
            A::StartNewLine,
            A::StartNewLineBefore,
            A::EditorNewline,
            A::EditorBackspace,
            A::EditorDelete,
            A::EditorTab,
            A::EditorUnindent,
            A::EditorDeleteWordBack,
            A::EditorDeleteWordForward,
            A::EditorEscape,
            A::MoveLeft,
            A::MoveRight,
            A::MoveUp,
            A::MoveDown,
            A::MoveWordLeft,
            A::MoveWordRight,
            A::MoveLineStart,
            A::MoveLineEnd,
            A::MoveDocStart,
            A::MoveDocEnd,
            A::PageUp,
            A::PageDown,
            A::SelectLeft,
            A::SelectRight,
            A::SelectUp,
            A::SelectDown,
            A::SelectWordLeft,
            A::SelectWordRight,
            A::SelectLineStart,
            A::SelectLineEnd,
            A::SelectDocStart,
            A::SelectDocEnd,
            A::ScrollUp,
            A::ScrollDown,
        ],
    ),
    ("Alt+Enter, Go to Test and the tab's corner", &[A::MinifyJson, A::SortJsonKeys, A::CheckRegex, A::CreateTest, A::LiveResults, A::PinFragment, A::ExplainCode]),
    ("Find Action, whose list begins with the last actions", &[A::RepeatLastAction]),
    ("the title bar of a window with one file", &[A::OpenFolderAsProject]),
    ("two selections, or the Python Console", &[A::CompareSpeed]),
    ("the Typed Code tab of Inspect Code", &[A::CollectTypes]),
    ("a script with a command line", &[A::RunWithForm]),
    ("the menu of a test run, the Profiler", &[A::SlowTests, A::TestPythons]),
    ("the run configurations list", &[A::StartTogether]),
    ("a test's context menu", &[A::RepeatTest]),
    ("Settings", &[A::ToggleTestFailures, A::ToggleDocCommands, A::ToggleExplainErrors, A::ToggleServerLinks, A::ToggleSoundWhenDone, A::ThemeFromPicture, A::Inspections]),
    ("the exception in the Debug window", &[A::SaveErrorSnapshot]),
    ("the menu of a line of a log", &[A::FindLogSource]),
    ("the Profiler window", &[A::ShowCallGraph]),
    ("the Run window", &[A::ShareError, A::CreateCrashTest, A::OpenRunServer, A::ShowThreads, A::ShareSiteByLink, A::ShowServerRequests]),
    ("a template's preview and an address of the Run window", &[A::LivePage]),
    ("Generate, in a model", &[A::CreateEntity]),
    ("the .http file and Services", &[A::CopyRequestAsCurl, A::CompareWithPreviousAnswer, A::CreateMockFromAnswer]),
    ("the Project view", &[A::CopyElement, A::DeleteElement, A::OpenSelected, A::RecentProjects, A::ShowProjectDiagram]),
    ("Python Console and Python Packages", &[A::RerunPythonConsole, A::StopPythonConsole, A::ClearPythonConsole, A::RefreshPythonPackages, A::InstallPythonPackage, A::UninstallPythonPackage]),
    (
        "the Database window, its consoles and grids",
        &[
            A::ExecuteQuery,
            A::NewDataSource,
            A::DataSourceProperties,
            A::OpenQueryConsole,
            A::EditTableData,
            A::RefreshDatabase,
            A::Disconnect,
            A::JumpToDdl,
            A::GridAddRow,
            A::GridDeleteRows,
            A::GridSetNull,
            A::GridSubmit,
            A::GridRevert,
            A::GridExport,
            A::ShowDatabaseDiagram,
            A::ExplainPlan,
            A::ExplainAnalyze,
            A::QueryHistory,
            A::ImportDataFromFile,
            A::CompareDatabases,
            A::GenerateSampleData,
        ],
    ),
];

impl Workspace {
    /// File › Recent Projects: the last projects but this one, each opening in a new window,
    /// then the Projects popup for the full list.
    fn recent_project_entries(&self) -> Vec<Entry> {
        let mut v: Vec<Entry> = super::project_ui::recent_projects()
            .into_iter()
            .filter(|p| !super::project_ui::same_path(p, &self.root))
            .take(10)
            .map(|p| Entry::Item {
                label: format!("{}  ·  {}", super::project_ui::folder_name(&p), p.display()),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                    this.project_cmd(super::project_ui::ProjectCmd::Go(p.clone(), true), window, cx)
                }),
            })
            .collect();
        if v.is_empty() {
            v.push(Entry::Item { label: tr("No recent projects").into(), shortcut: String::new(), enabled: false, run: Rc::new(|_: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {}) });
        }
        v.push(Entry::Separator);
        v.push(self.action_entry(tr("Manage Recent Projects…"), Action::RecentProjects, true, false));
        v
    }

    /// Whether the project or the open file has what `a` works on; without it the menu leaves
    /// `a` out. What is only missing for now is greyed out (`action_enabled`).
    fn in_main_menu(&self, a: Action, cx: &App) -> bool {
        let git = self.git(cx);
        match a {
            A::ToggleDataTree | A::CopyDataPath | A::ToggleCsvTable | A::ToggleLogView | A::ToggleTranslationsTable | A::ToggleTemplatePreview | A::MarkdownTableActions => self.action_enabled(a, cx),
            A::ExportNotebookToHtml | A::ExportNotebookToMarkdown | A::ExportNotebookToPython => self.action_enabled(a, cx),
            A::OpenTask | A::CreateIssue | A::ViewIssues | A::ViewActions => self.action_enabled(a, cx),
            A::ShowMigrations | A::AlembicTask | A::ManageTask => self.has_migrations() && self.action_enabled(a, cx),
            A::NewTour | A::AddTourStep => settings::code_tours(),
            A::TourNext | A::TourBack | A::EndTour => self.tour_plays(),
            A::ContinueRebase | A::SkipRebaseCommit | A::AbortRebase => git.is_some_and(|g| g.status.rebase.is_some()),
            A::ResolveConflicts => git.is_some_and(|g| g.status.changes.iter().any(|c| c.status == git::FileStatus::Conflict)),
            A::RunGitHooks | A::InstallGitHooks => self.has_git_hooks(cx),
            A::OthersCommits => git.is_some() && settings::current().team_news,
            A::CopyGitHubLink | A::CreatePullRequest | A::ViewPullRequests => self.pulls.service.is_some(),
            _ if a.info().group == "Git" => git.is_some(),
            _ => true,
        }
    }

    fn menu_rows(&self, rows: &[Row], editor: bool, cx: &App) -> Vec<Entry> {
        let mut v = Vec::new();
        let act = |label: &str, a: Action| self.in_main_menu(a, cx).then(|| self.action_entry(label, a, self.action_enabled(a, cx), editor));
        for r in rows {
            match r {
                Do(a) => v.extend(act(tr(self.action_title(*a)), *a)),
                Named(label, a) => v.extend(act(tr(label), *a)),
                Sub(label, rows) => {
                    let entries = self.menu_rows(rows, editor, cx);
                    if entries.iter().any(|e| !matches!(e, Entry::Separator)) {
                        // The site of the repository names the submenu of its actions.
                        let label = if *label == "GitHub" { self.pulls.service.map_or(*label, |s| s.name()) } else { label };
                        v.push(Entry::Submenu { label: tr(label).into(), entries });
                    }
                }
                Line => v.push(Entry::Separator),
                M(m) => v.extend(self.made_rows(*m, cx)),
            }
        }
        // What was left out leaves no line at an edge or beside another.
        v.dedup_by(|b, a| matches!((a, b), (Entry::Separator, Entry::Separator)));
        if matches!(v.first(), Some(Entry::Separator)) {
            v.remove(0);
        }
        if matches!(v.last(), Some(Entry::Separator)) {
            v.pop();
        }
        v
    }

    pub(super) fn menu_part(&self, part: Part, cx: &App) -> Vec<Entry> {
        let rows = match part {
            Part::Folding => FOLDING,
            Part::Refactor => REFACTOR,
        };
        self.menu_rows(rows, true, cx)
    }

    fn made_rows(&self, m: Made, cx: &App) -> Vec<Entry> {
        let item = |label: &str, run: super::menu_ui::MenuFn| Entry::Item { label: label.into(), shortcut: String::new(), enabled: true, run };
        match m {
            Made::RecentProjects => vec![Entry::Submenu { label: tr("Recent Projects").into(), entries: self.recent_project_entries() }],
            Made::Exit => vec![item(
                tr("Exit"),
                Rc::new(|this, _, cx| {
                    if this.save_all_for_quit(cx) {
                        cx.quit();
                    }
                }),
            )],
            Made::ToolWindows => self.tool_window_entries(cx),
            // The labels say whether the mode is on (Enter / Exit).
            Made::Modes => [
                (super::zen_ui::Mode::Presentation, A::TogglePresentationMode),
                (super::zen_ui::Mode::DistractionFree, A::ToggleDistractionFreeMode),
                (super::zen_ui::Mode::Zen, A::ToggleZenMode),
            ]
            .map(|(mode, a)| self.action_entry(&self.zen_label(mode), a, true, false))
            .into(),
            Made::ToolButtons => vec![Entry::Submenu { label: tr("Tool Window Buttons").into(), entries: self.tool_button_entries() }],
            Made::Layouts => self.layout_entries(),
            Made::Deployment => vec![self.deploy_menu(false)],
            Made::CreateRepository if self.git(cx).is_none() => vec![item(tr("Create Git Repository…"), Rc::new(|this, _, cx| this.create_git_repo(cx)))],
            Made::CreateRepository => Vec::new(),
        }
    }

    pub(super) fn main_menu_entries(&self, cx: &App) -> Vec<Entry> {
        MENUS.iter().map(|m| Entry::Submenu { label: tr(m.name).into(), entries: self.menu_rows(m.rows, m.editor, cx) }).collect()
    }

    /// File > Open File…: files open in tabs of this project; a picked folder is a project.
    pub(super) fn open_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    for p in paths {
                        if p.is_dir() {
                            this.project_cmd(super::project_ui::ProjectCmd::Go(p, true), window, cx);
                        } else {
                            this.open_file(&p, window, cx);
                        }
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn actions(rows: &[Row], out: &mut Vec<Action>) {
        for r in rows {
            match r {
                Do(a) | Named(_, a) => out.push(*a),
                Sub(_, rows) => actions(rows, out),
                M(Made::ToolWindows) => out.extend(keymap::ALL_ACTIONS.iter().filter(|a| super::super::tool_strips_ui::is_tool_window(**a))),
                M(Made::Modes) => out.extend([A::TogglePresentationMode, A::ToggleDistractionFreeMode, A::ToggleZenMode]),
                M(Made::Layouts) => out.extend([A::SaveLayoutAsNew, A::RestoreCurrentLayout]),
                M(Made::Deployment) => out.extend(keymap::ALL_ACTIONS.iter().filter(|a| a.info().group == "Deployment")),
                M(_) | Line => {}
            }
        }
    }

    #[test]
    fn every_action_is_in_a_menu_or_has_another_place() {
        let mut found = Vec::new();
        MENUS.iter().for_each(|m| actions(m.rows, &mut found));
        found.extend(NOT_IN_MENUS.iter().flat_map(|(_, a)| a.iter()));
        // Python Console and Python Packages are tool windows that Tools has too.
        let twice = [A::TogglePythonConsole, A::TogglePythonPackages];
        let mut seen = HashSet::new();
        for a in &found {
            assert!(seen.insert(*a) || twice.contains(a), "{a:?} has two places");
        }
        let lost: Vec<_> = keymap::ALL_ACTIONS.iter().filter(|a| !seen.contains(a)).collect();
        assert!(lost.is_empty(), "give these a place in MENUS or NOT_IN_MENUS (docs/design/placement.md): {lost:?}");
    }

    #[test]
    fn a_menu_fits_a_small_screen() {
        fn longest(rows: &[Row]) -> usize {
            rows.iter().map(|r| if let Sub(_, rows) = r { longest(rows) } else { 0 }).max().unwrap_or(0).max(rows.iter().filter(|r| !matches!(r, Line)).count())
        }
        for m in MENUS {
            assert!(longest(m.rows) <= 22, "{} is too long", m.name);
        }
    }
}
