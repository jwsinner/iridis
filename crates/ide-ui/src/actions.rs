//! App actions, key bindings, and the command list shown in the command palette.
//!
//! `secondary-` in a binding below is Ctrl on Windows/Linux and Cmd on macOS (see `sk!`).

use gpui_kit::component::input;
use gpui_kit::*;

actions!(
    iridis,
    [
        OpenFolder,
        Save,
        CloseTab,
        QuickOpen,
        CommandPalette,
        GoToSymbol,
        ToggleTheme,
        ToggleNavigator,
        ShowFiles,
        ShowOutline,
        FindInProject,
        NextTab,
        PreviousTab,
        RevealActiveFile,
        RefreshProject,
        AboutPerformance,
        OpenLogFolder,
        ToggleComment,
        FormatDocument,
        FormatSelection,
        ToggleFormatOnSave,
        ShowFormatterOutput,
        FoldAll,
        UnfoldAll,
        RestoreUnsaved,
        TrustFolder,
        RevokeTrust,
        ManageTrustedFolders,
        NewFile,
        NewFolder,
        RenameEntry,
        DeleteEntry,
        OpenIex,
        GoToDefinition,
        FindReferences,
        NavigateBack,
        ShowHover,
        TriggerSuggest,
        ToggleProblems,
        RestartExpert,
        ExpertDetails,
        RunAllTests,
        RunTestAtCursor,
        RunTestFile,
        RerunFailedTests,
        RerunLastTests,
        StopTestRun,
        ToggleStaleTests,
        ShowTests,
        ShowRunDock,
        ShowTestResults,
        MixCompile,
        MixDepsGet,
        MixRunTask,
        ShowChanges,
        OpenChanges,
        OpenStagedChanges,
        NextChange,
        PreviousChange,
        RefreshGit,
        ShowPackages,
        SearchHexPackages,
        AddDependency,
        Quit,
    ]
);

/// Picker navigation (bound in the `Picker` context, handled in the capture phase so the
/// query field's own up/down handling doesn't win).
pub mod picker {
    use gpui_kit::*;
    actions!(
        picker,
        [SelectPrev, SelectNext, Confirm, Dismiss, PageUp, PageDown]
    );
}

/// Key context of the workspace root element.
pub const WORKSPACE: &str = "Workspace";
/// Key context of the picker overlay.
pub const PICKER: &str = "Picker";
/// Key context of gpui-base's editor (its own LSP actions are bound there).
pub const EDITOR: &str = "Input && mode == editor";

/// Platform modifier: `cmd-` on macOS, `ctrl-` elsewhere (`KeyBinding::new` can't resolve
/// gpui's `secondary-` without an OS argument).
macro_rules! sk {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

/// Bind keys and global actions.
pub fn init(cx: &mut App) {
    let ws = Some(WORKSPACE);
    let pk = Some(PICKER);
    cx.bind_keys([
        KeyBinding::new(sk!("o"), OpenFolder, ws),
        KeyBinding::new(sk!("s"), Save, ws),
        KeyBinding::new(sk!("w"), CloseTab, ws),
        KeyBinding::new(sk!("p"), QuickOpen, ws),
        KeyBinding::new(sk!("shift-p"), CommandPalette, ws),
        KeyBinding::new(sk!("shift-f"), FindInProject, ws),
        KeyBinding::new("f1", CommandPalette, ws),
        KeyBinding::new(sk!("shift-o"), GoToSymbol, ws),
        KeyBinding::new(sk!("t"), GoToSymbol, ws),
        KeyBinding::new(sk!("b"), ToggleNavigator, ws),
        KeyBinding::new(sk!("shift-e"), ShowFiles, ws),
        KeyBinding::new(sk!("shift-a"), ShowOutline, ws),
        KeyBinding::new("ctrl-tab", NextTab, ws),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, ws),
        KeyBinding::new("ctrl-pagedown", NextTab, ws),
        KeyBinding::new("ctrl-pageup", PreviousTab, ws),
        KeyBinding::new(sk!("q"), Quit, ws),
        KeyBinding::new(sk!("/"), ToggleComment, ws),
        // Formatting (C-07; ADR 0363): VS Code's Format Document and Format Selection.
        KeyBinding::new("shift-alt-f", FormatDocument, ws),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-k cmd-f"
            } else {
                "ctrl-k ctrl-f"
            },
            FormatSelection,
            ws,
        ),
        // Language features (C-04). F12 and Ctrl+Space go straight to the editor's actions.
        KeyBinding::new("f12", input::GoToDefinition, Some(EDITOR)),
        KeyBinding::new("ctrl-space", input::ShowCompletions, Some(EDITOR)),
        KeyBinding::new(sk!("k ctrl-i"), input::ShowHover, Some(EDITOR)),
        KeyBinding::new("shift-f12", FindReferences, ws),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "ctrl--"
            } else {
                "alt-left"
            },
            NavigateBack,
            ws,
        ),
        KeyBinding::new(sk!("shift-m"), ToggleProblems, ws),
        // Git (C-09; ADR 0322): VS Code's "Go to Next/Previous Change".
        KeyBinding::new("alt-f5", NextChange, ws),
        KeyBinding::new("shift-alt-f5", PreviousChange, ws),
        KeyBinding::new(sk!("shift-g"), ShowChanges, ws),
        KeyBinding::new("up", picker::SelectPrev, pk),
        KeyBinding::new("down", picker::SelectNext, pk),
        KeyBinding::new("ctrl-p", picker::SelectPrev, pk),
        KeyBinding::new("ctrl-n", picker::SelectNext, pk),
        KeyBinding::new("pageup", picker::PageUp, pk),
        KeyBinding::new("pagedown", picker::PageDown, pk),
        KeyBinding::new("enter", picker::Confirm, pk),
        KeyBinding::new("escape", picker::Dismiss, pk),
    ]);
}

/// A command shown in the command palette.
pub struct CommandSpec {
    /// Display name.
    pub name: &'static str,
    /// Extra words the palette matches on.
    pub aliases: &'static str,
    /// Shortcut shown next to the name (Windows/Linux notation).
    pub shortcut: &'static str,
    /// Builds the action to dispatch.
    pub action: fn() -> Box<dyn Action>,
}

/// Every command in the palette, in display order for an empty query.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "Go to File…",
        aliases: "quick open find file goto",
        shortcut: "Ctrl+P",
        action: || Box::new(QuickOpen),
    },
    CommandSpec {
        name: "Go to Symbol…",
        aliases: "module function outline jump goto definition",
        shortcut: "Ctrl+Shift+O",
        action: || Box::new(GoToSymbol),
    },
    CommandSpec {
        name: "Go to Definition",
        aliases: "jump declaration lsp expert navigate",
        shortcut: "F12",
        action: || Box::new(GoToDefinition),
    },
    CommandSpec {
        name: "Find References",
        aliases: "usages callers uses lsp expert",
        shortcut: "Shift+F12",
        action: || Box::new(FindReferences),
    },
    CommandSpec {
        name: "Navigate Back",
        aliases: "previous location jump return",
        shortcut: "Alt+Left",
        action: || Box::new(NavigateBack),
    },
    CommandSpec {
        name: "Show Hover",
        aliases: "documentation docs type spec info",
        shortcut: "Ctrl+K Ctrl+I",
        action: || Box::new(ShowHover),
    },
    CommandSpec {
        name: "Trigger Suggest",
        aliases: "completion autocomplete intellisense",
        shortcut: "Ctrl+Space",
        action: || Box::new(TriggerSuggest),
    },
    CommandSpec {
        name: "Toggle Problems",
        aliases: "diagnostics errors warnings panel",
        shortcut: "Ctrl+Shift+M",
        action: || Box::new(ToggleProblems),
    },
    CommandSpec {
        name: "Restart Expert",
        aliases: "language server lsp reload",
        shortcut: "",
        action: || Box::new(RestartExpert),
    },
    CommandSpec {
        name: "Expert Status…",
        aliases: "language server lsp log crash details",
        shortcut: "",
        action: || Box::new(ExpertDetails),
    },
    CommandSpec {
        name: "Run All Tests",
        aliases: "mix test exunit suite run tests",
        shortcut: "",
        action: || Box::new(RunAllTests),
    },
    CommandSpec {
        name: "Run Test at Cursor",
        aliases: "mix test exunit line describe current test",
        shortcut: "",
        action: || Box::new(RunTestAtCursor),
    },
    CommandSpec {
        name: "Run Tests in Current File",
        aliases: "mix test exunit file module",
        shortcut: "",
        action: || Box::new(RunTestFile),
    },
    CommandSpec {
        name: "Rerun All Failed Tests",
        aliases: "mix test --failed exunit failures",
        shortcut: "",
        action: || Box::new(RerunFailedTests),
    },
    CommandSpec {
        name: "Rerun Last Test Run",
        aliases: "mix test exunit again repeat",
        shortcut: "",
        action: || Box::new(RerunLastTests),
    },
    CommandSpec {
        name: "Stop Test Run",
        aliases: "cancel mix test exunit kill",
        shortcut: "",
        action: || Box::new(StopTestRun),
    },
    CommandSpec {
        name: "Toggle Stale Tests on Save",
        aliases: "mix test --stale exunit watch auto run save setting",
        shortcut: "",
        action: || Box::new(ToggleStaleTests),
    },
    CommandSpec {
        name: "Show Tests",
        aliases: "exunit test navigator tree",
        shortcut: "",
        action: || Box::new(ShowTests),
    },
    CommandSpec {
        name: "Show Run Dock",
        aliases: "output jobs mix runs console",
        shortcut: "",
        action: || Box::new(ShowRunDock),
    },
    CommandSpec {
        name: "Show Test Results",
        aliases: "failure cockpit assertion diff stack exunit",
        shortcut: "",
        action: || Box::new(ShowTestResults),
    },
    CommandSpec {
        name: "Mix: Compile",
        aliases: "mix compile build",
        shortcut: "",
        action: || Box::new(MixCompile),
    },
    CommandSpec {
        name: "Mix: Get Dependencies",
        aliases: "mix deps.get deps dependencies fetch hex",
        shortcut: "",
        action: || Box::new(MixDepsGet),
    },
    CommandSpec {
        name: "Mix: Run Task…",
        aliases: "mix task run custom",
        shortcut: "",
        action: || Box::new(MixRunTask),
    },
    CommandSpec {
        name: "Show Changes",
        aliases: "git status source control scm modified changed files vc-01",
        shortcut: "Ctrl+Shift+G",
        action: || Box::new(ShowChanges),
    },
    CommandSpec {
        name: "Git: Open Changes",
        aliases: "diff compare working tree index modified current file",
        shortcut: "",
        action: || Box::new(OpenChanges),
    },
    CommandSpec {
        name: "Git: Open Staged Changes",
        aliases: "diff cached index head staged current file",
        shortcut: "",
        action: || Box::new(OpenStagedChanges),
    },
    CommandSpec {
        name: "Go to Next Change",
        aliases: "git hunk diff gutter next modified",
        shortcut: "Alt+F5",
        action: || Box::new(NextChange),
    },
    CommandSpec {
        name: "Go to Previous Change",
        aliases: "git hunk diff gutter previous modified",
        shortcut: "Shift+Alt+F5",
        action: || Box::new(PreviousChange),
    },
    CommandSpec {
        name: "Git: Refresh",
        aliases: "status reload rescan repository branch",
        shortcut: "",
        action: || Box::new(RefreshGit),
    },
    CommandSpec {
        name: "Add Dependency…",
        aliases: "hex package deps mix.exs install library pk-02",
        shortcut: "",
        action: || Box::new(AddDependency),
    },
    CommandSpec {
        name: "Search Hex Packages",
        aliases: "hex.pm package library find deps pk-01",
        shortcut: "",
        action: || Box::new(SearchHexPackages),
    },
    CommandSpec {
        name: "Show Packages",
        aliases: "hex dependencies installed deps navigator pk-03",
        shortcut: "",
        action: || Box::new(ShowPackages),
    },
    CommandSpec {
        name: "Open Folder…",
        aliases: "open project directory workspace",
        shortcut: "Ctrl+O",
        action: || Box::new(OpenFolder),
    },
    CommandSpec {
        name: "Save",
        aliases: "write file",
        shortcut: "Ctrl+S",
        action: || Box::new(Save),
    },
    CommandSpec {
        name: "Close Tab",
        aliases: "close editor file",
        shortcut: "Ctrl+W",
        action: || Box::new(CloseTab),
    },
    CommandSpec {
        name: "Toggle Line Comment",
        aliases: "comment uncomment # editor",
        shortcut: "Ctrl+/",
        action: || Box::new(ToggleComment),
    },
    CommandSpec {
        name: "Format Document",
        aliases: "format mix format beautify prettify formatter expert",
        shortcut: "Shift+Alt+F",
        action: || Box::new(FormatDocument),
    },
    CommandSpec {
        name: "Format Selection",
        aliases: "format lines range mix format formatter",
        shortcut: "Ctrl+K Ctrl+F",
        action: || Box::new(FormatSelection),
    },
    CommandSpec {
        name: "Toggle Format on Save",
        aliases: "format on save setting formatter mix format",
        shortcut: "",
        action: || Box::new(ToggleFormatOnSave),
    },
    CommandSpec {
        name: "Show Formatter Output",
        aliases: "format error details mix format log",
        shortcut: "",
        action: || Box::new(ShowFormatterOutput),
    },
    CommandSpec {
        name: "Fold All",
        aliases: "collapse folding regions modules functions editor",
        shortcut: "",
        action: || Box::new(FoldAll),
    },
    CommandSpec {
        name: "Unfold All",
        aliases: "expand folding regions editor",
        shortcut: "",
        action: || Box::new(UnfoldAll),
    },
    CommandSpec {
        name: "Restore Unsaved Changes…",
        aliases: "recovery crash snapshot recover unsaved backup",
        shortcut: "",
        action: || Box::new(RestoreUnsaved),
    },
    CommandSpec {
        name: "Open IEx",
        aliases: "repl console iex shell interactive elixir",
        shortcut: "",
        action: || Box::new(OpenIex),
    },
    CommandSpec {
        name: "New File…",
        aliases: "create add touch file",
        shortcut: "",
        action: || Box::new(NewFile),
    },
    CommandSpec {
        name: "New Folder…",
        aliases: "create add mkdir directory folder",
        shortcut: "",
        action: || Box::new(NewFolder),
    },
    CommandSpec {
        name: "Rename…",
        aliases: "rename move file folder mv",
        shortcut: "F2",
        action: || Box::new(RenameEntry),
    },
    CommandSpec {
        name: "Delete…",
        aliases: "delete remove trash file folder rm",
        shortcut: "Del (in Files)",
        action: || Box::new(DeleteEntry),
    },
    CommandSpec {
        name: "Trust This Folder",
        aliases: "trust security restricted mode allow run project code workspace trust",
        shortcut: "",
        action: || Box::new(TrustFolder),
    },
    CommandSpec {
        name: "Revoke Trust for This Folder",
        aliases: "untrust distrust restricted mode security stop",
        shortcut: "",
        action: || Box::new(RevokeTrust),
    },
    CommandSpec {
        name: "Manage Trusted Folders…",
        aliases: "trust list security settings revoke",
        shortcut: "",
        action: || Box::new(ManageTrustedFolders),
    },
    CommandSpec {
        name: "Toggle Light/Dark Theme",
        aliases: "theme color scheme appearance dark mode light mode",
        shortcut: "",
        action: || Box::new(ToggleTheme),
    },
    CommandSpec {
        name: "Toggle Navigator",
        aliases: "sidebar file tree hide show panel",
        shortcut: "Ctrl+B",
        action: || Box::new(ToggleNavigator),
    },
    CommandSpec {
        name: "Find in Project",
        aliases: "search grep replace find in files project search",
        shortcut: "Ctrl+Shift+F",
        action: || Box::new(FindInProject),
    },
    CommandSpec {
        name: "Show Files",
        aliases: "explorer file tree navigator",
        shortcut: "Ctrl+Shift+E",
        action: || Box::new(ShowFiles),
    },
    CommandSpec {
        name: "Show Application Outline",
        aliases: "application browser modules functions structure outline nv-01",
        shortcut: "Ctrl+Shift+A",
        action: || Box::new(ShowOutline),
    },
    CommandSpec {
        name: "Reveal Active File in Tree",
        aliases: "locate select show in explorer",
        shortcut: "",
        action: || Box::new(RevealActiveFile),
    },
    CommandSpec {
        name: "Next Tab",
        aliases: "switch editor",
        shortcut: "Ctrl+Tab",
        action: || Box::new(NextTab),
    },
    CommandSpec {
        name: "Previous Tab",
        aliases: "switch editor",
        shortcut: "Ctrl+Shift+Tab",
        action: || Box::new(PreviousTab),
    },
    CommandSpec {
        name: "Refresh Project",
        aliases: "reload rescan files tree outline",
        shortcut: "",
        action: || Box::new(RefreshProject),
    },
    CommandSpec {
        name: "About / Performance",
        aliases: "startup timing perf version info memory",
        shortcut: "",
        action: || Box::new(AboutPerformance),
    },
    CommandSpec {
        name: "Open Log Folder",
        aliases: "logs diagnostics debug report issue",
        shortcut: "",
        action: || Box::new(OpenLogFolder),
    },
    CommandSpec {
        name: "Quit",
        aliases: "exit close app",
        shortcut: "Ctrl+Q",
        action: || Box::new(Quit),
    },
];
