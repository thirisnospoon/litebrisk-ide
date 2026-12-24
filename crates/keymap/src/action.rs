/// Static description of an action, shown in Find Action (Ctrl+Shift+A) and menus.
#[derive(Clone, Copy, Debug)]
pub struct ActionInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub group: &'static str,
}

macro_rules! actions {
    ($( $variant:ident => $title:literal, $group:literal; )*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Action { $( $variant, )* }

        pub const ALL_ACTIONS: &[Action] = &[ $( Action::$variant, )* ];

        impl Action {
            pub fn info(self) -> ActionInfo {
                match self {
                    $( Action::$variant => ActionInfo {
                        id: stringify!($variant),
                        title: $title,
                        group: $group,
                    }, )*
                }
            }

            pub fn from_id(id: &str) -> Option<Self> {
                match id {
                    $( stringify!($variant) => Some(Action::$variant), )*
                    _ => None,
                }
            }
        }
    };
}

actions! {
    // Navigation
    SearchEverywhere => "Search Everywhere", "Navigate";
    FindAction => "Find Action", "Navigate";
    RepeatLastAction => "Repeat Last Action", "Navigate";
    GotoClass => "Go to Class", "Navigate";
    GotoFile => "Go to File", "Navigate";
    GotoSymbol => "Go to Symbol", "Navigate";
    RecentFiles => "Recent Files", "Navigate";
    RecentLocations => "Recent Locations", "Navigate";
    LastEditLocation => "Last Edit Location", "Navigate";
    GotoLine => "Go to Line:Column", "Navigate";
    GotoDeclaration => "Go to Declaration or Usages", "Navigate";
    GotoImplementation => "Go to Implementation(s)", "Navigate";
    GotoTypeDeclaration => "Go to Type Declaration", "Navigate";
    GotoSuperMethod => "Go to Super Method", "Navigate";
    GotoRelated => "Go to Related Symbol", "Navigate";
    TypeHierarchy => "Type Hierarchy", "Navigate";
    GotoTest => "Go to Test", "Navigate";
    CallHierarchy => "Call Hierarchy", "Navigate";
    NavigateBack => "Back", "Navigate";
    NavigateForward => "Forward", "Navigate";
    NextMethod => "Next Method", "Navigate";
    PreviousMethod => "Previous Method", "Navigate";
    NextError => "Next Highlighted Error", "Navigate";
    PreviousError => "Previous Highlighted Error", "Navigate";
    FileStructurePopup => "File Structure", "Navigate";
    SelectIn => "Select In…", "Navigate";
    QuickDefinition => "Quick Definition", "Navigate";
    QuickDocumentation => "Quick Documentation", "Navigate";
    ParameterInfo => "Parameter Info", "Navigate";
    TypeInfo => "Type Info", "View";
    FindUsages => "Find Usages", "Navigate";
    ShowUsages => "Show Usages", "Navigate";
    ToggleBookmark => "Toggle Bookmark", "Navigate";
    ToggleBookmarkWithMnemonic => "Toggle Bookmark with Mnemonic", "Navigate";
    ShowBookmarks => "Show Bookmarks", "Navigate";
    EditBookmark => "Edit Bookmark Description…", "Navigate";
    RestoreBookmark => "Restore Removed Bookmark", "Navigate";
    ExportBookmarks => "Export Bookmarks to Markdown…", "Navigate";
    NewTour => "New Code Tour…", "Code Tours";
    AddTourStep => "Add Code Tour Step…", "Code Tours";
    TourNext => "Next Step of Code Tour", "Code Tours";
    TourBack => "Previous Step of Code Tour", "Code Tours";
    EndTour => "End Code Tour", "Code Tours";

    // Find / replace
    Find => "Find…", "Find";
    Replace => "Replace…", "Find";
    FindInFiles => "Find in Files", "Find";
    ReplaceInFiles => "Replace in Files", "Find";
    SearchStructurally => "Search Structurally…", "Find";
    ReplaceStructurally => "Replace Structurally…", "Find";
    FindNext => "Find Next Occurrence", "Find";
    FindPrevious => "Find Previous Occurrence", "Find";

    // Code
    ShowIntentionActions => "Show Context Actions", "Code";
    CodeCompletion => "Basic Completion", "Code";
    SmartCompletion => "Type-Matching Completion", "Code";
    CompleteStatement => "Complete Current Statement", "Code";
    InsertLiveTemplate => "Insert Live Template", "Code";
    SurroundWith => "Surround With", "Code";
    Generate => "Generate…", "Code";
    OverrideMethods => "Override Methods…", "Code";
    ImplementMethods => "Implement Methods…", "Code";
    CommentLine => "Comment with Line Comment", "Code";
    CommentBlock => "Comment with Block Comment", "Code";
    ReformatCode => "Reformat Code", "Code";
    MinifyJson => "Minify JSON", "Code";
    SortJsonKeys => "Sort JSON Keys", "Code";
    OptimizeImports => "Optimize Imports", "Code";
    CodeCleanup => "Code Cleanup", "Code";
    InspectCode => "Inspect Code…", "Code";
    // The reports and tools around Inspect Code, for Find Action and the keymap.
    FindUnusedCode => "Unused Code…", "Code Quality";
    TypeCoverage => "Typed Code…", "Code Quality";
    CodeComplexity => "Complexity…", "Code Quality";
    HotSpots => "Hot Spots…", "Code Quality";
    ImportCycles => "Cyclic Dependencies…", "Code Quality";
    CollectTypes => "Collect Types from a Run", "Code Quality";
    UpgradePython => "Upgrade to a Newer Python…", "Code Quality";
    CheckDeployment => "Check Before Deployment…", "Code Quality";
    SlowImports => "Slow Imports", "Code Quality";
    FindMemoryLeaks => "Find Memory Leaks", "Run";
    CompareSpeed => "Compare Speed…", "Code Quality";
    RepeatTest => "Run Test Repeatedly…", "Code Quality";
    LocateDuplicates => "Locate Duplicates…", "Analyze Code";
    Inspections => "Inspections…", "Settings";
    VulnerableDependencies => "Vulnerable Dependencies", "Code";
    Unwrap => "Unwrap/Remove…", "Code";
    ExpandRegion => "Expand", "Code";
    CollapseRegion => "Collapse", "Code";
    ExpandAll => "Expand All", "Code";
    CollapseAll => "Collapse All", "Code";

    // In context only (Alt+Enter, Go to Test) and in Find Action: no menu lists this group.
    CheckRegex => "Check RegExp", "Code in Context";
    CreateTest => "Create New Test…", "Code in Context";

    // Refactor
    RefactorThis => "Refactor This", "Refactor";
    Rename => "Rename", "Refactor";
    ChangeSignature => "Change Signature", "Refactor";
    ConvertToPackage => "Convert to Python Package", "Refactor";
    ConvertToModule => "Convert to Python Module", "Refactor";
    ExtractVariable => "Extract Variable", "Refactor";
    ExtractMethod => "Extract Method", "Refactor";
    ExtractConstant => "Extract Constant", "Refactor";
    IntroduceParameter => "Introduce Parameter", "Refactor";
    IntroduceField => "Introduce Field", "Refactor";
    Inline => "Inline", "Refactor";
    Move => "Move", "Refactor";
    CopyClass => "Copy Class", "Refactor";
    PullMembersUp => "Pull Members Up", "Refactor";
    PushMembersDown => "Push Members Down", "Refactor";
    ExtractSuperclass => "Extract Superclass", "Refactor";
    SafeDelete => "Safe Delete", "Refactor";

    // Editing
    Undo => "Undo", "Edit";
    Redo => "Redo", "Edit";
    Cut => "Cut", "Edit";
    Copy => "Copy", "Edit";
    Paste => "Paste", "Edit";
    PasteFromHistory => "Paste from History", "Edit";
    PasteJsonAsClasses => "Paste JSON as Classes…", "Edit";
    CopyPath => "Copy Path/Reference", "Edit";
    CopyCodeAsPicture => "Copy Code as Picture…", "Edit";
    SelectAll => "Select All", "Edit";
    DuplicateLine => "Duplicate Line or Selection", "Edit";
    DeleteLine => "Delete Line", "Edit";
    JoinLines => "Join Lines", "Edit";
    ToggleCase => "Toggle Case", "Edit";
    InsertSequence => "Insert Sequence…", "Edit";
    ConvertSelection => "Convert Selection…", "Edit";
    ConvertDataFormat => "Convert Data Format…", "Edit";
    MoveLineUp => "Move Line Up", "Edit";
    MoveLineDown => "Move Line Down", "Edit";
    MoveStatementUp => "Move Statement Up", "Edit";
    MoveStatementDown => "Move Statement Down", "Edit";
    ExtendSelection => "Extend Selection", "Edit";
    ShrinkSelection => "Shrink Selection", "Edit";
    SortLinesAscending => "Sort Lines Ascending", "Lines";
    SortLinesDescending => "Sort Lines Descending", "Lines";
    SortLinesIgnoreCase => "Sort Lines Ignoring Case", "Lines";
    SortLinesNumeric => "Sort Lines as Numbers", "Lines";
    SortLinesByLength => "Sort Lines by Length", "Lines";
    RemoveDuplicateLines => "Remove Duplicate Lines", "Lines";
    RemoveDuplicateLinesSorted => "Remove Duplicate Lines and Sort", "Lines";
    RemoveEmptyLines => "Remove Empty Lines", "Lines";
    TrimTrailingWhitespace => "Trim Trailing Whitespace", "Lines";
    ReverseLines => "Reverse Lines", "Lines";
    ShuffleLines => "Shuffle Lines", "Lines";
    KeepMatchingLines => "Keep Lines Matching Find", "Lines";
    DeleteMatchingLines => "Delete Lines Matching Find", "Lines";
    AddCaretNextOccurrence => "Add Selection for Next Occurrence", "Edit";
    UnselectOccurrence => "Unselect Occurrence", "Edit";
    SelectAllOccurrences => "Select All Occurrences", "Edit";
    CloneCaretAbove => "Clone Caret Above", "Edit";
    CloneCaretBelow => "Clone Caret Below", "Edit";
    ToggleColumnSelectionMode => "Column Selection Mode", "Edit";
    StartNewLine => "Start New Line", "Edit";
    StartNewLineBefore => "Start New Line Before Current", "Edit";
    EditorNewline => "Enter", "Edit";
    EditorBackspace => "Backspace", "Edit";
    EditorDelete => "Delete", "Edit";
    EditorTab => "Tab", "Edit";
    EditorUnindent => "Unindent", "Edit";
    EditorDeleteWordBack => "Delete to Word Start", "Edit";
    EditorDeleteWordForward => "Delete to Word End", "Edit";
    EditorEscape => "Escape", "Edit";

    // Caret movement
    MoveLeft => "Left", "Caret";
    MoveRight => "Right", "Caret";
    MoveUp => "Up", "Caret";
    MoveDown => "Down", "Caret";
    MoveWordLeft => "Move Caret to Previous Word", "Caret";
    MoveWordRight => "Move Caret to Next Word", "Caret";
    MoveLineStart => "Move Caret to Line Start", "Caret";
    MoveLineEnd => "Move Caret to Line End", "Caret";
    MoveDocStart => "Move Caret to Text Start", "Caret";
    MoveDocEnd => "Move Caret to Text End", "Caret";
    PageUp => "Page Up", "Caret";
    PageDown => "Page Down", "Caret";
    SelectLeft => "Left with Selection", "Caret";
    SelectRight => "Right with Selection", "Caret";
    SelectUp => "Up with Selection", "Caret";
    SelectDown => "Down with Selection", "Caret";
    SelectWordLeft => "Previous Word with Selection", "Caret";
    SelectWordRight => "Next Word with Selection", "Caret";
    SelectLineStart => "Line Start with Selection", "Caret";
    SelectLineEnd => "Line End with Selection", "Caret";
    SelectDocStart => "Text Start with Selection", "Caret";
    SelectDocEnd => "Text End with Selection", "Caret";
    ScrollUp => "Scroll Up", "Caret";
    ScrollDown => "Scroll Down", "Caret";

    // Files and tabs
    SaveAll => "Save All", "File";
    OpenProject => "Open…", "File";
    OpenFile => "Open File…", "File";
    MainMenu => "Main Menu", "View";
    NewProject => "New Project…", "File";
    GetFromVcs => "Get from Version Control…", "File";
    RecentProjects => "Recent Projects", "File";
    NewElement => "New…", "File";
    CopyElement => "Copy…", "File";
    DeleteElement => "Delete…", "File";
    CloseTab => "Close Tab", "File";
    NextTab => "Select Next Tab", "File";
    PreviousTab => "Select Previous Tab", "File";
    CloseOtherTabs => "Close Other Tabs", "File";
    CloseAllTabs => "Close All Tabs", "File";
    CloseTabsToRight => "Close Tabs to the Right", "File";
    CloseTabsToLeft => "Close Tabs to the Left", "File";
    ReopenClosedTab => "Reopen Closed Tab", "File";
    PinTab => "Pin Tab", "File";
    SplitVertically => "Split Right", "Window";
    SplitHorizontally => "Split Down", "Window";
    Unsplit => "Unsplit", "Window";
    MoveToOppositeGroup => "Move to Opposite Group", "Window";
    NextSplitter => "Go to Next Splitter", "Window";
    Settings => "Settings…", "File";
    Keymap => "Keymap", "File";
    CheckForUpdates => "Check for Updates", "Help";
    WhatsNew => "What's New in Litebrisk IDE", "Help";
    SupportProject => "Support Litebrisk IDE", "Help";
    FirstRunSetup => "First-Run Setup…", "Help";
    MyProductivity => "My Productivity", "Help";
    About => "About Litebrisk IDE", "Help";
    IncreaseFontSize => "Increase Font Size in All Editors", "View";
    DecreaseFontSize => "Decrease Font Size in All Editors", "View";
    ResetFontSize => "Reset Font Size", "View";
    ZoomInIde => "Zoom In IDE", "View";
    ZoomOutIde => "Zoom Out IDE", "View";
    ResetIdeZoom => "Reset IDE Zoom", "View";
    QuickSwitchTheme => "Switch Theme…", "View";
    ThemeFromPicture => "Theme from Picture…", "Appearance";
    MemoryUse => "Memory Use", "View";
    ToggleDistractionFreeMode => "Toggle Distraction Free Mode", "Appearance";
    ToggleZenMode => "Toggle Zen Mode", "Appearance";
    TogglePresentationMode => "Toggle Presentation Mode", "Appearance";
    ToggleShownShortcuts => "Show Pressed Shortcuts", "Appearance";
    NewUntitled => "Untitled File", "File";
    SaveAs => "Save As…", "File";
    OpenFolderAsProject => "Open Folder as Project", "File";
    UndoReplaceInFiles => "Undo Replace in Files", "Edit";
    FileEncoding => "File Encoding…", "File";
    PowerSaveMode => "Power Save Mode", "File";
    CleanScreenshot => "Clean Screenshot…", "Edit";
    ExportSettings => "Export Settings…", "File";
    ImportSettings => "Import Settings…", "File";
    ShowWhitespaces => "Show Whitespaces", "Active Editor";
    ToggleSoftWrap => "Soft-Wrap", "Active Editor";
    ToggleVimMode => "Vim Mode", "Active Editor";
    ToggleDataTree => "JSON or XML as Tree", "Active Editor";
    CopyDataPath => "Copy Path of the Value", "Edit";
    ToggleFocusMode => "Focus Mode", "Active Editor";
    PinFragment => "Pin Fragment", "Active Editor";
    ExplainCode => "Explain This Code", "Active Editor";
    ToggleCsvTable => "CSV as Table", "Active Editor";
    ToggleTranslationsTable => "Translations as Table", "Active Editor";
    ToggleTemplatePreview => "Template Preview", "Active Editor";
    MarkdownTableActions => "Markdown Table Actions…", "Active Editor";
    ToggleLogView => "Log View", "Active Editor";
    ToggleTestFailures => "Show Failed Tests in the Code", "Active Editor";
    ToggleDocCommands => "Show Run Marks in Markdown Files", "Active Editor";
    ToggleExplainErrors => "Explain Errors in Plain Words", "Run";
    ToggleServerLinks => "Offer to Open Servers in the Browser", "Run";
    ToggleSoundWhenDone => "Sound When a Long Run Ends", "Run";
    ProjectStructure => "Project Structure", "File";
    ReloadFromDisk => "Reload All from Disk", "File";
    Print => "Print…", "File";
    ExportToHtml => "Export to HTML…", "File";
    ExportToPdf => "Export to PDF…", "File";
    ExportNotebookToHtml => "Export Notebook to HTML…", "File";
    ExportNotebookToMarkdown => "Export Notebook to Markdown…", "File";
    ExportNotebookToPython => "Export Notebook to Python File…", "File";
    OpenSelected => "Open / Jump to Source", "File";

    // Run / Debug
    Run => "Run", "Run";
    Debug => "Debug", "Run";
    RunContext => "Run Context Configuration", "Run";
    DebugContext => "Debug Context Configuration", "Run";
    Stop => "Stop", "Run";
    Rerun => "Rerun", "Run";
    RepeatFailure => "Run Again and Stop at the Failure", "Run";
    RunAnything => "Run Anything", "Run";
    BuildExecutable => "Build an Executable…", "Run";
    ReleaseVersion => "Release a Version…", "Run";
    RunWithForm => "Run with a Form…", "Run";
    TestChanges => "Run Tests for Changes…", "Run";
    SlowTests => "Slow Tests", "Run";
    StartTogether => "Start Everything Together…", "Run";
    TestPythons => "Run Tests on Several Pythons…", "Run";

    AnalyzeStackTrace => "Analyze Stack Trace…", "Run";
    ShowCallGraph => "Call Graph of the Last Profile", "Run";
    SaveErrorSnapshot => "Save Error Snapshot…", "Run";
    FindLogSource => "Find the Code That Wrote This Line", "Navigate";
    ShareError => "Share Error…", "Run";
    CreateCrashTest => "Create Test from This Crash", "Run";
    OpenRunServer => "Open in Browser", "Run";
    RunWithCoverage => "Run with Coverage", "Run";
    Profile => "Profile", "Run";
    SelectRunConfiguration => "Run…", "Run";
    EditRunConfigurations => "Edit Configurations", "Run";
    ToggleBreakpoint => "Toggle Line Breakpoint", "Run";
    PrintUntilEnd => "Print Until the Program Ends…", "Run";
    ViewBreakpoints => "View Breakpoints", "Run";
    MuteBreakpoints => "Mute Breakpoints", "Run";
    StepOver => "Step Over", "Run";
    StepInto => "Step Into", "Run";
    SmartStepInto => "Smart Step Into", "Run";
    AttachToProcess => "Attach to Process…", "Run";
    StepOut => "Step Out", "Run";
    Resume => "Resume Program", "Run";
    SetNextStatement => "Jump to Cursor (Set Next Statement)", "Run";
    RunToCursor => "Run to Cursor", "Run";
    StepIntoMyCode => "Step Into My Code", "Run";
    ForceStepOver => "Force Step Over", "Run";
    ForceRunToCursor => "Force Run to Cursor", "Run";
    EvaluateExpression => "Evaluate Expression", "Run";
    ShowLineValue => "Show Value Beside the Line", "Run";
    ShowChainSteps => "Show Chain Steps", "Run";
    PauseProgram => "Pause Program", "Run";
    RerunDebug => "Rerun Debug Session", "Run";
    StopAllDebugSessions => "Stop All Debug Sessions", "Run";
    AddToWatches => "Add to Watches", "Run";

    // VCS
    Commit => "Commit", "Git";
    Push => "Push", "Git";
    UpdateProject => "Update Project", "Git";
    VcsQuickList => "VCS Operations", "Git";
    Branches => "Branches", "Git";
    ShowDiff => "Show Diff", "Git";
    RollbackChanges => "Rollback", "Git";
    Annotate => "Annotate with Git Blame", "Git";
    CopyGitHubLink => "Copy GitHub Link", "Git";
    ResolveConflicts => "Resolve Conflicts", "Git";
    StashChanges => "Stash Changes", "Git";
    UnstashChanges => "Unstash Changes", "Git";
    ShelveChanges => "Shelve Changes", "Git";
    UnshelveChanges => "Unshelve Changes", "Git";
    CreatePatch => "Create Patch", "Git";
    ApplyPatch => "Apply Patch", "Git";
    ShowFileHistory => "Show History", "Git";
    CompareWithBranch => "Compare with Branch…", "Git";
    UndoGitAction => "Undo Git Action…", "Git";
    Worktrees => "Worktrees…", "Git";
    ForgottenWork => "Forgotten Work…", "Git";
    SplitChanges => "Split into Commits…", "Git";
    WhoKnows => "Who Knows This…", "Git";
    FindBrokenCommit => "Find the Commit That Broke It…", "Git";
    OthersCommits => "Commits by Others Since My Last Work", "Git";
    InstallGitHooks => "Install Git Hooks (pre-commit)", "Git";
    RunGitHooks => "Run Git Hooks on All Files", "Git";
    Fetch => "Fetch", "Git";
    ShowLocalHistory => "Show Local History", "Local History";
    ShowTimeLine => "Local History: Show Time Line", "Local History";
    PutLabel => "Local History: Put Label…", "Local History";
    ViewPullRequests => "View Pull Requests", "Git";
    ViewActions => "View GitHub Actions", "Git";
    CreatePullRequest => "Create Pull Request…", "Git";
    ContinueRebase => "Continue Rebase", "Git";
    AbortRebase => "Abort Rebase", "Git";
    SkipRebaseCommit => "Skip Commit", "Git";
    NewScratchFile => "Scratch File", "File";

    // Database
    OpenTask => "Open Task…", "Tasks & Contexts";
    CreateIssue => "Create Issue…", "Tasks & Contexts";
    ViewIssues => "View Issues", "Tasks & Contexts";
    ExecuteQuery => "Execute", "Database";
    NewDataSource => "New Data Source", "Database";
    DataSourceProperties => "Data Source Properties", "Database";
    OpenQueryConsole => "Jump to Query Console", "Database";
    EditTableData => "Edit Data", "Database";
    RefreshDatabase => "Refresh Database", "Database";
    Disconnect => "Disconnect", "Database";
    JumpToDdl => "Jump to DDL", "Database";
    GridAddRow => "Add Row", "Database";
    GridDeleteRows => "Delete Rows", "Database";
    GridSetNull => "Set NULL", "Database";
    GridSubmit => "Submit Changes", "Database";
    GridRevert => "Revert Changes", "Database";
    GridExport => "Export Data…", "Database";
    ExplainPlan => "Explain Plan", "Database";
    ExplainAnalyze => "Explain Analyze…", "Database";
    QueryHistory => "Query History…", "Database";
    ImportDataFromFile => "Import Data from File…", "Database";
    CompareDatabases => "Compare Databases…", "Database";
    GenerateSampleData => "Generate Sample Data…", "Database";
    ShowMigrations => "Show Migrations", "Tools";
    AlembicTask => "Run Alembic Task…", "Tools";
    ManageTask => "Run manage.py Task…", "Tools";

    // From the context menus of the trees
    ShowDatabaseDiagram => "Database: Show Diagram…", "Diagrams";
    ShowProjectDiagram => "Project: Show Diagram…", "Diagrams";

    // Compare and HTTP Client
    CompareFiles => "Compare Files", "Compare";
    CompareTables => "Compare Tables…", "Compare";
    CompareFolders => "Compare Directories…", "Compare";
    CompareWithClipboard => "Compare with Clipboard", "Compare";
    RunAllHttpRequests => "Run All Requests in File", "HTTP Client";
    CopyRequestAsCurl => "Copy Request as cURL", "HTTP Client";
    RequestsFromOpenApi => "Requests from OpenAPI Schema…", "HTTP Client";
    RequestAnswers => "Answers History", "HTTP Client";
    CompareWithPreviousAnswer => "Compare with Previous Answer", "HTTP Client";
    CreateMockFromAnswer => "Create Mock from This Answer", "HTTP Client";
    StartMockServer => "Start or Stop Mock Server", "HTTP Client";
    CheckUnderLoad => "Check under Load…", "HTTP Client";
    ShowServerRequests => "Requests of the Server", "HTTP Client";
    ShareSiteByLink => "Show Site by a Link…", "HTTP Client";
    ApiPage => "API Page", "HTTP Client";
    GenerateTsClient => "Generate TypeScript Client…", "HTTP Client";
    UpdateTsClient => "Update TypeScript Client", "HTTP Client";
    ReceiveWebhooks => "Receive Webhooks", "HTTP Client";
    LivePage => "Reload Browser on Save", "HTTP Client";
    CreateEntity => "Schemas, Routes and Tests…", "Code";

    // Deployment
    BrowseRemoteHost => "Browse Remote Host", "Deployment";
    UploadToServer => "Upload to…", "Deployment";
    DownloadFromServer => "Download from…", "Deployment";
    CompareWithServer => "Compare with Deployed Version", "Deployment";
    SyncWithServer => "Sync with Deployed to…", "Deployment";
    UploadChangedFiles => "Upload Changed Files", "Deployment";
    DownloadChangedFiles => "Download Files Changed on Server", "Deployment";
    AutomaticUpload => "Automatic Upload", "Deployment";
    DeploymentConfiguration => "Deployment: Configuration…", "Deployment";

    // Python tools
    RunCell => "Run Cell (# %%) in Python Console", "Tools";
    ExecuteSelection => "Execute Selection in Python Console", "Tools";
    LiveResults => "Live Results: Run the Code as You Type", "Scratch File";
    TogglePythonConsole => "Python Console", "Tools";
    RerunPythonConsole => "Rerun Python Console", "Python Console";
    StopPythonConsole => "Stop Python Console", "Python Console";
    ClearPythonConsole => "Clear Python Console", "Python Console";
    TogglePythonPackages => "Python Packages", "Tools";
    SetUpProject => "Set Up Project…", "Python Environment";
    SyncPythonEnvironment => "Sync Python Environment (uv / Poetry)", "Python Environment";
    RefreshPythonPackages => "Reload Python Packages", "Python Packages";
    InstallPythonPackage => "Install Package…", "Python Packages";
    UninstallPythonPackage => "Uninstall Package", "Python Packages";
    CheckRequirements => "Find Unneeded and Missing Requirements", "Python Packages";

    // Tool windows
    ToggleDatabaseWindow => "Database", "Tool Windows";
    TogglePlotsWindow => "Plots", "Tool Windows";
    ToggleProjectWindow => "Project", "Tool Windows";
    ToggleBookmarksWindow => "Bookmarks", "Tool Windows";
    ToggleToursWindow => "Code Tours", "Tool Windows";
    ToggleFindWindow => "Find", "Tool Windows";
    ToggleRunWindow => "Run", "Tool Windows";
    ToggleDebugWindow => "Debug", "Tool Windows";
    ToggleProblemsWindow => "Problems", "Tool Windows";
    ToggleStructureWindow => "Structure", "Tool Windows";
    ToggleServicesWindow => "Services", "Tool Windows";
    ToggleGitWindow => "Git", "Tool Windows";
    ToggleCommitWindow => "Commit", "Tool Windows";
    ToggleTerminalWindow => "Terminal", "Tool Windows";
    ToggleTodoWindow => "TODO", "Tool Windows";
    ToggleEndpointsWindow => "Endpoints", "Tool Windows";
    ToggleCoverageWindow => "Coverage", "Tool Windows";
    ToggleProfilerWindow => "Profiler", "Tool Windows";
    TogglePullRequestsWindow => "Pull Requests", "Tool Windows";
    HideAllToolWindows => "Hide All Tool Windows", "Tool Windows";
    ShowThreads => "Show Threads of the Running Program", "Run Window";
    RestoreCurrentLayout => "Restore Current Layout", "Layouts";
    SaveLayoutAsNew => "Save Current Layout as New…", "Layouts";
    HideActiveToolWindow => "Hide Active Tool Window", "Tool Windows";
    FocusEditor => "Focus Editor", "Tool Windows";
}
