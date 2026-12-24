//! App actions, key bindings, and the command list shown in the command palette.
//!
//! `secondary-` in a binding below is Ctrl on Windows/Linux and Cmd on macOS (see `sk!`).

use gpui_kit::component::input;
use gpui_kit::*;

actions!(
    iridis,
    [
        OpenFolder,
        NewProject,
        // Generators, previewed before they write (C-17; ADR 0517).
        Generate,
        GenerateLiveView,
        GenerateAuth,
        GenerateMigration,
        UndoLastGenerator,
        // Refactoring, previewed before it writes (C-19; ADR 0547).
        RenameSymbol,
        RefactorThis,
        ExtractFunction,
        ExtractModuleAttribute,
        InlineVariable,
        IntroduceAlias,
        ConvertPipeToCalls,
        ConvertToPipe,
        UndoLastRefactoring,
        // Actionable errors (O-02; ADR 0861): the last error's suspect line and its fixes.
        GoToSuspect,
        Save,
        CloseTab,
        QuickOpen,
        CommandPalette,
        GoToSymbol,
        ToggleTheme,
        // Appearance and keys (B-07; ADRs 0452, 0454).
        ThemeLight,
        ThemeDark,
        ThemeSystem,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        OpenSettingsFile,
        OpenKeymapFile,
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
        ExportDiagnostics,
        WhatsNew,
        ToggleComment,
        FormatDocument,
        FormatSelection,
        ToggleFormatOnSave,
        // Credo and Dialyzer in Problems (C-22).
        RunCredo,
        RunDialyzer,
        CancelLintRuns,
        ToggleCredoOnSave,
        // Phoenix and Ecto (C-23; ADR 0903).
        ShowRoutes,
        ShowSchemas,
        ShowMigrations,
        CheckRoutesWithMix,
        RefreshMigrationStatus,
        EctoMigrate,
        EctoRollback,
        CompletionAcceptBoth,
        CompletionAcceptTab,
        CompletionAcceptEnter,
        ShowFormatterOutput,
        WarmUpSettings,
        CancelWarmUp,
        ShowDependencyFetch,
        FoldAll,
        UnfoldAll,
        RestoreUnsaved,
        TrustFolder,
        RevokeTrust,
        ManageTrustedFolders,
        ToolchainDoctor,
        NewFile,
        NewFolder,
        RenameEntry,
        DeleteEntry,
        // Delete to the trash and its Undo; permanent delete, asked first (ADR 1092).
        DeletePermanently,
        UndoDelete,
        OpenIex,
        Recompile,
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
        NextDiagnostic,
        PreviousDiagnostic,
        ToggleVimMode,
        // Import from Neovim (V-02; ADR 0749): mappings, leader and options into keymap.txt.
        ImportFromNeovim,
        // Editor groups (B-08; ADRs 0770-0779).
        SplitRight,
        SplitDown,
        FocusGroupLeft,
        FocusGroupRight,
        FocusGroupUp,
        FocusGroupDown,
        FocusGroup1,
        FocusGroup2,
        FocusGroup3,
        MoveTabToGroupLeft,
        MoveTabToGroupRight,
        MoveTabToGroupUp,
        MoveTabToGroupDown,
        CloseGroup,
        CloseOtherGroups,
        ResetGroupSizes,
        // Tab commands (B-08; ADR 0779), targets of V-02's bufferline translations.
        CloseOtherTabs,
        CloseTabsToLeft,
        CloseTabsToRight,
        FirstTab,
        LastTab,
        PinTab,
        // Editor toggles (B-08; ADR 0778).
        ToggleLineNumbers,
        ToggleWhitespace,
        ToggleIndentGuides,
        ToggleInlineDiagnostics,
        ToggleSoftWrap,
        RefreshGit,
        // Git writes and history (C-09b; ADRs 0810-0829). Each one is an explicit command.
        StageHunk,
        UnstageHunk,
        DiscardHunk,
        StageFile,
        UnstageFile,
        DiscardFile,
        StageAll,
        UnstageAll,
        GitCommit,
        GitAmend,
        GitRemoveStaleLock,
        ToggleBlame,
        BlameLine,
        SwitchBranch,
        CreateBranch,
        GitFetch,
        GitPull,
        GitPush,
        GitLog,
        FileHistory,
        ShowPackages,
        SearchHexPackages,
        AddDependency,
        RunApp,
        RunAppPlain,
        StopApp,
        DetachRuntime,
        ShowRuntime,
        RefreshRuntime,
        ShowConsole,
        // Readable output (O-01; ADRs 0790-0809).
        ToggleReadableOutput,
        OutputErrorsOnly,
        OutputShowOnlyNew,
        OutputCycleLevel,
        OutputPause,
        OutputFollow,
        OutputSearch,
        OpenLastErrorReadable,
        PasteReadableOutput,
        ShowTerminal,
        NewTerminal,
        RunConfigurations,
        // The debugger (DBG-10; ADRs 0550-0557).
        DebugApp,
        DebugContinue,
        DebugPause,
        DebugStepOver,
        DebugStepInto,
        DebugStepOut,
        DebugRunToCursor,
        DebugStop,
        DebugDetach,
        DebugResumeAll,
        // DBG-09: `+D` on every app launch (ADR 0917).
        ToggleDebugOnLaunch,
        ToggleBreakpoint,
        ClearAllBreakpoints,
        ShowDebug,
        // Evaluate and trace in the running app (C-20; ADRs 0646, 0647).
        EvaluateSelection,
        ChooseEvaluationTarget,
        TraceCalls,
        StopTracing,
        ShowCalls,
        // The macro viewer (C-18).
        ToggleMacroViewer,
        MacroOneMoreLevel,
        MacroOneLevelLess,
        MacroExpandFully,
        MacroOwnLayers,
        MacroNextExample,
        MacroRestartVm,
        // Learning while you work (N-01; ADRs 0697, 0700).
        ApplySuggestedFix,
        KeysForThisView,
        // Escape in a sidebar or dock panel goes back to the editor (hardening E; ADR 1020).
        FocusEditor,
        Quit,
        // The macOS application menu (ADR 0372).
        HideApp,
        HideOtherApps,
        ShowAllApps,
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

/// Key context of the navigator (the sidebar) and of the bottom dock (ADR 1020): Escape
/// in either goes back to the editor, as in IntelliJ's tool windows. The terminal keeps its
/// Escape (Vim, less, fzf run there).
pub const NAVIGATOR: &str = "Navigator";
pub const DOCK: &str = "Dock";
const DOCK_ESCAPE: &str = "Dock && !Terminal";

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
    cx.bind_keys(default_bindings());
}

/// The workspace's and the picker's default bindings (the user keymap goes over them).
pub fn default_bindings() -> Vec<KeyBinding> {
    let ws = Some(WORKSPACE);
    let pk = Some(PICKER);
    vec![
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
        // VS Code's terminal keys, on Control on every OS (C-06).
        KeyBinding::new("ctrl-`", ShowTerminal, ws),
        KeyBinding::new("ctrl-shift-`", NewTerminal, ws),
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
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-k cmd-i"
            } else {
                "ctrl-k ctrl-i"
            },
            input::ShowHover,
            Some(EDITOR),
        ),
        KeyBinding::new("shift-f12", FindReferences, ws),
        // Refactoring (C-19; ADR 0547): IntelliJ's Shift+F6 and VS Code's F2 (in the
        // editor; F2 in Files renames the file) rename; Ctrl/Cmd+. lists the quick fixes
        // at the cursor, then the refactorings (O-02; ADR 0861; over the editor's own
        // code-action key).
        KeyBinding::new("shift-f6", RenameSymbol, ws),
        KeyBinding::new("f2", RenameSymbol, Some(EDITOR)),
        KeyBinding::new(sk!("."), RefactorThis, ws),
        KeyBinding::new(sk!("."), RefactorThis, Some(EDITOR)),
        // Go to Suspect (O-02): F4, free in every keymap Iridis ships.
        KeyBinding::new("f4", GoToSuspect, ws),
        KeyBinding::new("f4", GoToSuspect, Some(EDITOR)),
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
        // The macro viewer (C-18): X for eXpand.
        KeyBinding::new(sk!("shift-x"), ToggleMacroViewer, ws),
        // Git (C-09; ADR 0322): VS Code's "Go to Next/Previous Change".
        KeyBinding::new("alt-f5", NextChange, ws),
        KeyBinding::new("shift-alt-f5", PreviousChange, ws),
        KeyBinding::new(sk!("shift-g"), ShowChanges, ws),
        // Recompile in IEx (C-10; ADR 0471): sends `recompile` at an idle `iex>` prompt.
        KeyBinding::new(sk!("alt-r"), Recompile, ws),
        KeyBinding::new("up", picker::SelectPrev, pk),
        KeyBinding::new("down", picker::SelectNext, pk),
        KeyBinding::new("ctrl-p", picker::SelectPrev, pk),
        KeyBinding::new("ctrl-n", picker::SelectNext, pk),
        KeyBinding::new("pageup", picker::PageUp, pk),
        KeyBinding::new("pagedown", picker::PageDown, pk),
        KeyBinding::new("enter", picker::Confirm, pk),
        KeyBinding::new("escape", picker::Dismiss, pk),
        // Hardening E (ADR 1020): Escape in a panel focuses the editor again. A view's own
        // Escape (a filter, a field with a popup, a dialog) is deeper and goes first.
        KeyBinding::new("escape", FocusEditor, Some(NAVIGATOR)),
        KeyBinding::new("escape", FocusEditor, Some(DOCK_ESCAPE)),
        // Zoom (B-07): every editor's and browser's keys; `=` is the unshifted `+`.
        KeyBinding::new(sk!("="), ZoomIn, ws),
        KeyBinding::new(sk!("+"), ZoomIn, ws),
        KeyBinding::new(sk!("-"), ZoomOut, ws),
        KeyBinding::new(sk!("0"), ZoomReset, ws),
        // Settings: macOS's Cmd+, (Ctrl+, elsewhere, as in VS Code).
        KeyBinding::new(sk!(","), OpenSettingsFile, ws),
        // The debugger (ADR 0555): VS Code's keys on Windows and Linux, Xcode's on macOS.
        KeyBinding::new(debug_keys::bind::CONTINUE, DebugContinue, ws),
        KeyBinding::new(debug_keys::bind::STOP, DebugStop, ws),
        KeyBinding::new(debug_keys::bind::STEP_OVER, DebugStepOver, ws),
        KeyBinding::new(debug_keys::bind::STEP_INTO, DebugStepInto, ws),
        KeyBinding::new(debug_keys::bind::STEP_OUT, DebugStepOut, ws),
        KeyBinding::new(debug_keys::bind::RUN_TO_CURSOR, DebugRunToCursor, ws),
        KeyBinding::new(debug_keys::bind::TOGGLE_BREAKPOINT, ToggleBreakpoint, ws),
        KeyBinding::new(debug_keys::bind::SHOW_DEBUG, ShowDebug, ws),
        // Evaluate Selection (C-20; ADR 0646): Ctrl+Shift+Enter, ⇧⌘↩ on macOS. Neither the
        // editor nor any view binds it; Enter, Shift+Enter and Ctrl/Cmd+Enter stay the
        // editor's.
        KeyBinding::new(EVALUATE_SELECTION_KEY, EvaluateSelection, ws),
        // N-01 (ADRs 0697, 0700): IntelliJ's quick-fix key applies a diagnostic's safe fix;
        // `?` (outside text fields and the terminal) and VS Code's Ctrl/Cmd+K Ctrl/Cmd+S
        // open Keys for This View.
        KeyBinding::new("alt-enter", ApplySuggestedFix, ws),
        KeyBinding::new("?", KeysForThisView, Some(KEYS_SHEET_CONTEXT)),
        // Editor groups (B-08; ADR 0776): VS Code's keys. Split Right is ⌃⌘\ on macOS,
        // where ⌘\ is Xcode's breakpoint key (ADR 0555).
        KeyBinding::new(group_keys::bind::SPLIT_RIGHT, SplitRight, ws),
        KeyBinding::new(group_keys::bind::SPLIT_DOWN, SplitDown, ws),
        KeyBinding::new(sk!("k left"), FocusGroupLeft, ws),
        KeyBinding::new(sk!("k right"), FocusGroupRight, ws),
        KeyBinding::new(sk!("k up"), FocusGroupUp, ws),
        KeyBinding::new(sk!("k down"), FocusGroupDown, ws),
        KeyBinding::new(sk!("1"), FocusGroup1, ws),
        KeyBinding::new(sk!("2"), FocusGroup2, ws),
        KeyBinding::new(sk!("3"), FocusGroup3, ws),
        KeyBinding::new(group_keys::bind::MOVE_LEFT, MoveTabToGroupLeft, ws),
        KeyBinding::new(group_keys::bind::MOVE_RIGHT, MoveTabToGroupRight, ws),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-k cmd-s"
            } else {
                "ctrl-k ctrl-s"
            },
            KeysForThisView,
            ws,
        ),
    ]
    .into_iter()
    .chain(debug_keys::bind::PAUSE.map(|k| KeyBinding::new(k, DebugPause, ws)))
    .collect()
}

/// The editor groups' keys whose macOS form is not `Ctrl` → ⌘ (ADR 0776): Split Right is
/// ⌃⌘\\ (⌘\\ is Toggle Breakpoint there) and moving a tab between groups is ⌃⌘←/→ (VS
/// Code's macOS keys). Ctrl+Alt+Up/Down stay the editor's Add Cursor Above/Below; moving
/// a tab up or down is in the palette.
pub mod group_keys {
    const MAC: bool = cfg!(target_os = "macos");

    /// Split Right, in [`super::shortcut_label`]'s notation.
    pub const SPLIT_RIGHT: &str = if MAC { "Control+Ctrl+\\" } else { "Ctrl+\\" };
    /// Move the tab to the group on the left.
    pub const MOVE_LEFT: &str = if MAC {
        "Control+Ctrl+Left"
    } else {
        "Ctrl+Alt+Left"
    };
    /// Move the tab to the group on the right.
    pub const MOVE_RIGHT: &str = if MAC {
        "Control+Ctrl+Right"
    } else {
        "Ctrl+Alt+Right"
    };

    /// The same keys as GPUI binds them.
    pub mod bind {
        use super::MAC;
        /// Split Right.
        pub const SPLIT_RIGHT: &str = if MAC { "ctrl-cmd-\\" } else { "ctrl-\\" };
        /// Split Down.
        pub const SPLIT_DOWN: &str = if MAC {
            "cmd-k cmd-\\"
        } else {
            "ctrl-k ctrl-\\"
        };
        /// Move the tab left.
        pub const MOVE_LEFT: &str = if MAC {
            "ctrl-cmd-left"
        } else {
            "ctrl-alt-left"
        };
        /// Move the tab right.
        pub const MOVE_RIGHT: &str = if MAC {
            "ctrl-cmd-right"
        } else {
            "ctrl-alt-right"
        };
    }
}

/// Where `?` opens Keys for This View: anywhere but a text field or the terminal, where
/// it is typed.
pub const KEYS_SHEET_CONTEXT: &str = "Workspace && !Input && !Terminal";

/// Evaluate Selection's key as GPUI binds it (ADR 0646).
pub const EVALUATE_SELECTION_KEY: &str = sk!("shift-enter");

/// The debugger's default keys (ADR 0555). Windows and Linux: VS Code's (F5 Continue, or
/// Debug when nothing is paused; F10/F11/Shift+F11 steps; F9 breakpoint). macOS: Xcode's
/// (⌃⌘Y Continue, F6/F7/F8 steps, ⌘\ breakpoint, ⌘⇧Y the debug area), except Stop: ⇧⌘., as
/// ⌘. is Refactor This (C-19). The IntelliJ set (F8/F7/Shift+F8/F9) is a `keymap.txt` away;
/// the demo READMEs list it.
pub mod debug_keys {
    const MAC: bool = cfg!(target_os = "macos");

    /// Labels in [`super::shortcut_label`]'s notation (`Control+` is ⌃ on macOS).
    pub const CONTINUE: &str = if MAC { "Control+Ctrl+Y" } else { "F5" };
    /// Pause (no Xcode key of its own: ⌃⌘Y toggles there).
    pub const PAUSE: &str = if MAC { "" } else { "F6" };
    /// Stop.
    pub const STOP: &str = if MAC { "Ctrl+Shift+." } else { "Shift+F5" };
    /// Step over.
    pub const STEP_OVER: &str = if MAC { "F6" } else { "F10" };
    /// Step into.
    pub const STEP_INTO: &str = if MAC { "F7" } else { "F11" };
    /// Step out.
    pub const STEP_OUT: &str = if MAC { "F8" } else { "Shift+F11" };
    /// Run to cursor.
    pub const RUN_TO_CURSOR: &str = if MAC { "Control+Ctrl+C" } else { "Ctrl+F10" };
    /// Toggle breakpoint.
    pub const TOGGLE_BREAKPOINT: &str = if MAC { "Ctrl+\\" } else { "F9" };
    /// Show the Debug panel.
    pub const SHOW_DEBUG: &str = if MAC { "Ctrl+Shift+Y" } else { "Ctrl+Shift+D" };

    /// The same keys as GPUI binds them.
    pub mod bind {
        use super::MAC;
        /// Continue.
        pub const CONTINUE: &str = if MAC { "ctrl-cmd-y" } else { "f5" };
        /// Pause.
        pub const PAUSE: Option<&str> = if MAC { None } else { Some("f6") };
        /// Stop.
        pub const STOP: &str = if MAC { "cmd-shift-." } else { "shift-f5" };
        /// Step over.
        pub const STEP_OVER: &str = if MAC { "f6" } else { "f10" };
        /// Step into.
        pub const STEP_INTO: &str = if MAC { "f7" } else { "f11" };
        /// Step out.
        pub const STEP_OUT: &str = if MAC { "f8" } else { "shift-f11" };
        /// Run to cursor.
        pub const RUN_TO_CURSOR: &str = if MAC { "ctrl-cmd-c" } else { "ctrl-f10" };
        /// Toggle breakpoint.
        pub const TOGGLE_BREAKPOINT: &str = if MAC { "cmd-\\" } else { "f9" };
        /// Show the Debug panel.
        pub const SHOW_DEBUG: &str = if MAC { "cmd-shift-y" } else { "ctrl-shift-d" };
    }

    /// IntelliJ's debugger keys as `keymap.txt` lines (Windows and Linux), for users who
    /// want them instead. The demo READMEs print the same lines; a test parses them.
    #[cfg(test)]
    pub const INTELLIJ_KEYMAP: &str = "iridis-keymap 1
# IntelliJ debugger keys (Windows and Linux)
f9        DebugContinue
f8        DebugStepOver
f7        DebugStepInto
shift-f8  DebugStepOut
alt-f9    DebugRunToCursor
ctrl-f2   DebugStop
ctrl-f8   ToggleBreakpoint
shift-f9  DebugApp
";

    /// IntelliJ's debugger keys as `keymap.txt` lines (macOS).
    #[cfg(test)]
    pub const INTELLIJ_KEYMAP_MAC: &str = "iridis-keymap 1
# IntelliJ debugger keys (macOS)
alt-cmd-r  DebugContinue
f8         DebugStepOver
f7         DebugStepInto
shift-f8   DebugStepOut
alt-f9     DebugRunToCursor
cmd-f2     DebugStop
cmd-f8     ToggleBreakpoint
ctrl-d     DebugApp
";
}

/// `s`, a shortcut in Windows/Linux notation (`Ctrl+Shift+P`), as this OS shows it. On
/// macOS that is Apple's glyph order (⌃⌥⇧⌘) with the keys [`init`] binds there: `Ctrl`
/// becomes ⌘, except for the chords that stay on Control (Ctrl+Tab, Ctrl+Space); Alt+Left
/// (back) is ⌃- and Del in Files is ⌘⌫ (ADR 0372).
pub fn shortcut_label(s: &'static str) -> SharedString {
    if cfg!(target_os = "macos") {
        SharedString::from(mac_label(s))
    } else {
        SharedString::new_static(s)
    }
}

fn mac_label(s: &str) -> String {
    match s {
        "Alt+Left" => return "⌃-".to_owned(),
        // Finder's Delete Immediately (ADR 1092).
        "Shift+Del (in Files)" => return "⌥⌘⌫ (in Files)".to_owned(),
        "Ctrl+Shift+Enter" => return "⇧⌘↩".to_owned(),
        "" => return String::new(),
        _ => {}
    }
    let (keys, rest) = match s.find(" (") {
        Some(i) => s.split_at(i),
        None => (s, ""),
    };
    let chords: Vec<String> = keys
        .split(' ')
        .map(|chord| {
            let parts: Vec<&str> = chord.split('+').collect();
            let (key, mods) = match parts.split_last() {
                // "Ctrl++" style chords do not occur; a lone "+" is the key.
                Some((k, m)) => (*k, m),
                None => (chord, &[][..]),
            };
            let stays_ctrl = matches!(key, "Tab" | "Space" | "PgUp" | "PgDn" | "`");
            let has = |m: &str| mods.contains(&m);
            let mut out = String::new();
            // `Control+` is the Control key itself (Xcode's ⌃⌘Y), never ⌘.
            if (has("Ctrl") && stays_ctrl) || has("Control") {
                out.push('⌃');
            }
            if has("Alt") {
                out.push('⌥');
            }
            if has("Shift") {
                out.push('⇧');
            }
            if has("Ctrl") && !stays_ctrl {
                out.push('⌘');
            }
            match key {
                "Del" => {
                    out.push('⌘');
                    out.push('⌫');
                }
                "Esc" => out.push('⎋'),
                "Left" => out.push('←'),
                "Right" => out.push('→'),
                "Up" => out.push('↑'),
                "Down" => out.push('↓'),
                k => out.push_str(k),
            }
            out
        })
        .collect();
    let mut out = chords.join(" ");
    out.push_str(rest);
    out
}

/// A command shown in the command palette.
pub struct CommandSpec {
    /// Display name.
    pub name: &'static str,
    /// Extra words the palette matches on.
    pub aliases: &'static str,
    /// Shortcut shown next to the name (Windows/Linux notation; [`shortcut_label`] turns
    /// it into this OS's).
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
        name: "Warm-Up on Open…",
        aliases: "warm warmup setting compile background deps.get open prefetch c-08",
        shortcut: "",
        action: || Box::new(WarmUpSettings),
    },
    CommandSpec {
        name: "Cancel Warm-Up",
        aliases: "warm warmup stop cancel background compile",
        shortcut: "",
        action: || Box::new(CancelWarmUp),
    },
    CommandSpec {
        name: "Show Dependency Fetch",
        aliases: "deps.get fetch rollback restore add dependency hex mix.lock",
        shortcut: "",
        action: || Box::new(ShowDependencyFetch),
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
        name: "Go to Next Problem in File",
        aliases: "diagnostic error warning next ]d",
        shortcut: "",
        action: || Box::new(NextDiagnostic),
    },
    CommandSpec {
        name: "Go to Previous Problem in File",
        aliases: "diagnostic error warning previous [d",
        shortcut: "",
        action: || Box::new(PreviousDiagnostic),
    },
    CommandSpec {
        name: "Toggle Vim Mode",
        aliases: "vim vi neovim modal keys normal insert editor.vim keybindings",
        shortcut: "",
        action: || Box::new(ToggleVimMode),
    },
    CommandSpec {
        name: "Import from Neovim…",
        aliases: "nvim neovim vim lazyvim kickstart init.lua init.vim vimrc mappings keymap leader migrate",
        shortcut: "",
        action: || Box::new(ImportFromNeovim),
    },
    CommandSpec {
        name: "Git: Refresh",
        aliases: "status reload rescan repository branch",
        shortcut: "",
        action: || Box::new(RefreshGit),
    },
    CommandSpec {
        name: "Git: Stage Hunk",
        aliases: "add hunk change selection lines cursor index stage",
        shortcut: "",
        action: || Box::new(StageHunk),
    },
    CommandSpec {
        name: "Git: Unstage Hunk",
        aliases: "reset undo stage hunk index cursor",
        shortcut: "",
        action: || Box::new(UnstageHunk),
    },
    CommandSpec {
        name: "Git: Discard Hunk…",
        aliases: "revert reset restore hunk change cursor checkout",
        shortcut: "",
        action: || Box::new(DiscardHunk),
    },
    CommandSpec {
        name: "Git: Stage File",
        aliases: "add buffer current file index",
        shortcut: "",
        action: || Box::new(StageFile),
    },
    CommandSpec {
        name: "Git: Unstage File",
        aliases: "reset restore staged buffer current file",
        shortcut: "",
        action: || Box::new(UnstageFile),
    },
    CommandSpec {
        name: "Git: Discard File Changes…",
        aliases: "revert reset restore checkout buffer current file",
        shortcut: "",
        action: || Box::new(DiscardFile),
    },
    CommandSpec {
        name: "Git: Stage All Changes",
        aliases: "add all -A everything",
        shortcut: "",
        action: || Box::new(StageAll),
    },
    CommandSpec {
        name: "Git: Unstage All",
        aliases: "reset restore staged everything",
        shortcut: "",
        action: || Box::new(UnstageAll),
    },
    CommandSpec {
        name: "Git: Commit",
        aliases: "commit message staged save snapshot",
        shortcut: "",
        action: || Box::new(GitCommit),
    },
    CommandSpec {
        name: "Git: Amend Last Commit",
        aliases: "commit --amend fix last message",
        shortcut: "",
        action: || Box::new(GitAmend),
    },
    CommandSpec {
        name: "Git: Remove Stale Index Lock",
        aliases: "index.lock locked unable to create file exists killed git jb-18",
        shortcut: "",
        action: || Box::new(GitRemoveStaleLock),
    },
    CommandSpec {
        name: "Git: Toggle Blame",
        aliases: "blame annotate gutter author who changed line history",
        shortcut: "",
        action: || Box::new(ToggleBlame),
    },
    CommandSpec {
        name: "Git: Blame Line",
        aliases: "blame line commit author who changed cursor",
        shortcut: "",
        action: || Box::new(BlameLine),
    },
    CommandSpec {
        name: "Git: Switch Branch…",
        aliases: "checkout branches ahead behind upstream switch",
        shortcut: "",
        action: || Box::new(SwitchBranch),
    },
    CommandSpec {
        name: "Git: Create Branch…",
        aliases: "new branch checkout -b switch -c",
        shortcut: "",
        action: || Box::new(CreateBranch),
    },
    CommandSpec {
        name: "Git: Fetch",
        aliases: "fetch remote origin download update",
        shortcut: "",
        action: || Box::new(GitFetch),
    },
    CommandSpec {
        name: "Git: Pull",
        aliases: "pull remote origin merge rebase update",
        shortcut: "",
        action: || Box::new(GitPull),
    },
    CommandSpec {
        name: "Git: Push",
        aliases: "push remote origin upload publish",
        shortcut: "",
        action: || Box::new(GitPush),
    },
    CommandSpec {
        name: "Git: Log",
        aliases: "log history commits recent",
        shortcut: "",
        action: || Box::new(GitLog),
    },
    CommandSpec {
        name: "Git: File History",
        aliases: "log history commits current file follow",
        shortcut: "",
        action: || Box::new(FileHistory),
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
        name: "New Project…",
        aliases: "create generate template mix new phx.new phoenix igniter initializr scaffold app",
        shortcut: "",
        action: || Box::new(NewProject),
    },
    CommandSpec {
        name: "Generate…",
        aliases: "generator phx.gen mix phx.gen.html phx.gen.json phx.gen.context phx.gen.schema igniter install scaffold preview",
        shortcut: "",
        action: || Box::new(Generate),
    },
    CommandSpec {
        name: "Generate LiveView Resource…",
        aliases: "phx.gen.live crud scaffold resource generator liveview new",
        shortcut: "",
        action: || Box::new(GenerateLiveView),
    },
    CommandSpec {
        name: "Generate Authentication…",
        aliases: "phx.gen.auth login register users accounts generator",
        shortcut: "",
        action: || Box::new(GenerateAuth),
    },
    CommandSpec {
        name: "Generate Migration…",
        aliases: "ecto.gen.migration ecto database table generator",
        shortcut: "",
        action: || Box::new(GenerateMigration),
    },
    CommandSpec {
        name: "Undo Last Generator",
        aliases: "revert generated files phx.gen rollback",
        shortcut: "",
        action: || Box::new(UndoLastGenerator),
    },
    CommandSpec {
        name: "Rename Symbol…",
        aliases: "refactor rename module function variable everywhere references",
        shortcut: "Shift+F6",
        action: || Box::new(RenameSymbol),
    },
    CommandSpec {
        name: "Refactor This…",
        aliases: "refactor code actions quick fix fixes extract inline pipe alias",
        shortcut: "Ctrl+.",
        action: || Box::new(RefactorThis),
    },
    CommandSpec {
        name: "Go to Suspect",
        aliases: "error crash failure jump suspect line fix actionable why",
        shortcut: "F4",
        action: || Box::new(GoToSuspect),
    },
    CommandSpec {
        name: "Extract Function…",
        aliases: "refactor extract method defp selection",
        shortcut: "",
        action: || Box::new(ExtractFunction),
    },
    CommandSpec {
        name: "Extract Module Attribute…",
        aliases: "refactor extract constant @attribute literal",
        shortcut: "",
        action: || Box::new(ExtractModuleAttribute),
    },
    CommandSpec {
        name: "Inline Variable",
        aliases: "refactor inline variable binding",
        shortcut: "",
        action: || Box::new(InlineVariable),
    },
    CommandSpec {
        name: "Introduce Alias",
        aliases: "refactor alias module shorten qualified",
        shortcut: "",
        action: || Box::new(IntroduceAlias),
    },
    CommandSpec {
        name: "Convert Pipe to Nested Calls",
        aliases: "refactor pipeline |> unpipe nested call",
        shortcut: "",
        action: || Box::new(ConvertPipeToCalls),
    },
    CommandSpec {
        name: "Convert to Pipe",
        aliases: "refactor pipeline |> pipe nested call",
        shortcut: "",
        action: || Box::new(ConvertToPipe),
    },
    CommandSpec {
        name: "Undo Last Refactoring",
        aliases: "refactor revert rename rollback",
        shortcut: "",
        action: || Box::new(UndoLastRefactoring),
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
    // Credo and Dialyzer (C-22; ADR 0830).
    CommandSpec {
        name: "Run Credo",
        aliases: "credo lint static analysis code style mix credo problems",
        shortcut: "",
        action: || Box::new(RunCredo),
    },
    CommandSpec {
        name: "Run Dialyzer",
        aliases: "dialyzer dialyxir types success typing plt static analysis mix dialyzer",
        shortcut: "",
        action: || Box::new(RunDialyzer),
    },
    CommandSpec {
        name: "Cancel Credo and Dialyzer Runs",
        aliases: "stop lint credo dialyzer plt",
        shortcut: "",
        action: || Box::new(CancelLintRuns),
    },
    CommandSpec {
        name: "Toggle Credo on Save",
        aliases: "credo lint on save setting",
        shortcut: "",
        action: || Box::new(ToggleCredoOnSave),
    },
    // Phoenix and Ecto (C-23; ADR 0903).
    CommandSpec {
        name: "Phoenix: Show Routes",
        aliases: "router routes explorer phx.routes controller liveview path url verified ~p",
        shortcut: "",
        action: || Box::new(ShowRoutes),
    },
    CommandSpec {
        name: "Phoenix: Check Routes with mix phx.routes",
        aliases: "router routes compare confirm phx.routes",
        shortcut: "",
        action: || Box::new(CheckRoutesWithMix),
    },
    CommandSpec {
        name: "Ecto: Show Schemas",
        aliases: "schema browser fields associations embeds changeset table database model",
        shortcut: "",
        action: || Box::new(ShowSchemas),
    },
    CommandSpec {
        name: "Ecto: Show Migrations",
        aliases: "migrations panel status database ecto.migrations",
        shortcut: "",
        action: || Box::new(ShowMigrations),
    },
    CommandSpec {
        name: "Ecto: Refresh Migration Status",
        aliases: "ecto.migrations status database up down",
        shortcut: "",
        action: || Box::new(RefreshMigrationStatus),
    },
    CommandSpec {
        name: "Ecto: Migrate (dev)…",
        aliases: "ecto.migrate run pending migrations database",
        shortcut: "",
        action: || Box::new(EctoMigrate),
    },
    CommandSpec {
        name: "Ecto: Roll Back One Migration (dev)…",
        aliases: "ecto.rollback step undo revert migration database",
        shortcut: "",
        action: || Box::new(EctoRollback),
    },
    // Which keys insert the selected completion (ADR 0590).
    CommandSpec {
        name: "Completion: Accept with Tab or Enter",
        aliases: "autocomplete suggestion insert key setting tab enter return",
        shortcut: "",
        action: || Box::new(CompletionAcceptBoth),
    },
    CommandSpec {
        name: "Completion: Accept with Tab Only",
        aliases: "autocomplete suggestion insert key setting tab",
        shortcut: "",
        action: || Box::new(CompletionAcceptTab),
    },
    CommandSpec {
        name: "Completion: Accept with Enter Only",
        aliases: "autocomplete suggestion insert key setting enter return",
        shortcut: "",
        action: || Box::new(CompletionAcceptEnter),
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
        name: "Run",
        aliases: "run app start server phx.server mix run runtime helper rt-01",
        shortcut: "",
        action: || Box::new(RunApp),
    },
    CommandSpec {
        name: "Run in IEx",
        aliases: "iex -S mix repl console shell interactive elixir open iex terminal",
        shortcut: "",
        action: || Box::new(OpenIex),
    },
    CommandSpec {
        name: "Recompile in IEx",
        aliases: "recompile reload iex hot code reload load saved changes c-10",
        shortcut: "",
        action: || Box::new(Recompile),
    },
    CommandSpec {
        name: "Run Plain (without the runtime helper)",
        aliases: "run app start uninstrumented plain no helper",
        shortcut: "",
        action: || Box::new(RunAppPlain),
    },
    CommandSpec {
        name: "Stop App",
        aliases: "stop kill end run app vm",
        shortcut: "",
        action: || Box::new(StopApp),
    },
    CommandSpec {
        name: "Runtime: Detach Helper",
        aliases: "detach runtime helper uninstrument keep running",
        shortcut: "",
        action: || Box::new(DetachRuntime),
    },
    CommandSpec {
        name: "Show Runtime",
        aliases: "runtime beam supervision tree processes observer nodes w1 rt-02 inspector",
        shortcut: "",
        action: || Box::new(ShowRuntime),
    },
    CommandSpec {
        name: "Runtime: Refresh",
        aliases: "refresh supervision tree processes nodes runtime",
        shortcut: "",
        action: || Box::new(RefreshRuntime),
    },
    CommandSpec {
        name: "Macro Viewer: Toggle",
        aliases: "macro expansion expand quote unquote defmacro use __using__ hygiene c-18",
        shortcut: "Ctrl+Shift+X",
        action: || Box::new(ToggleMacroViewer),
    },
    CommandSpec {
        name: "Macro Viewer: One More Level",
        aliases: "macro expand step in deeper expand_once",
        shortcut: "",
        action: || Box::new(MacroOneMoreLevel),
    },
    CommandSpec {
        name: "Macro Viewer: One Level Less",
        aliases: "macro expand step out shallower",
        shortcut: "",
        action: || Box::new(MacroOneLevelLess),
    },
    CommandSpec {
        name: "Macro Viewer: Expand Fully",
        aliases: "macro expand all prewalk full",
        shortcut: "",
        action: || Box::new(MacroExpandFully),
    },
    CommandSpec {
        name: "Macro Viewer: The Macro's Own Layers",
        aliases: "macro expand auto default target",
        shortcut: "",
        action: || Box::new(MacroOwnLayers),
    },
    CommandSpec {
        name: "Macro Viewer: Next Example Call",
        aliases: "macro example call site authoring defmacro",
        shortcut: "",
        action: || Box::new(MacroNextExample),
    },
    CommandSpec {
        name: "Macro Viewer: Restart the Scratch VM",
        aliases: "macro scratch vm restart kill reset",
        shortcut: "",
        action: || Box::new(MacroRestartVm),
    },
    CommandSpec {
        name: "Show Console",
        aliases: "console output app logs iex",
        shortcut: "",
        action: || Box::new(ShowConsole),
    },
    CommandSpec {
        name: "Output: Readable or Raw",
        aliases: "console output log raw readable toggle entries plain text",
        shortcut: "",
        action: || Box::new(ToggleReadableOutput),
    },
    CommandSpec {
        name: "Output: Errors Only",
        aliases: "console output log filter errors crashes exceptions",
        shortcut: "",
        action: || Box::new(OutputErrorsOnly),
    },
    CommandSpec {
        name: "Output: Show Only New",
        aliases: "console output log since last save recompile new filter",
        shortcut: "",
        action: || Box::new(OutputShowOnlyNew),
    },
    CommandSpec {
        name: "Output: Filter by Level",
        aliases: "console output log level warning error info debug filter",
        shortcut: "",
        action: || Box::new(OutputCycleLevel),
    },
    CommandSpec {
        name: "Output: Pause or Resume",
        aliases: "console output log pause resume freeze stop scrolling",
        shortcut: "",
        action: || Box::new(OutputPause),
    },
    CommandSpec {
        name: "Output: Follow",
        aliases: "console output log follow tail end scroll bottom",
        shortcut: "",
        action: || Box::new(OutputFollow),
    },
    CommandSpec {
        name: "Output: Search",
        aliases: "console output log find search filter text",
        shortcut: "",
        action: || Box::new(OutputSearch),
    },
    CommandSpec {
        name: "Open Last Error in Readable View",
        aliases: "terminal console output error crash stack trace readable last",
        shortcut: "",
        action: || Box::new(OpenLastErrorReadable),
    },
    CommandSpec {
        name: "Paste as Readable Output",
        aliases: "paste clipboard log stack trace crash readable output",
        shortcut: "",
        action: || Box::new(PasteReadableOutput),
    },
    CommandSpec {
        name: "Show Terminal",
        aliases: "terminal shell console pty bash zsh powershell",
        shortcut: "Ctrl+`",
        action: || Box::new(ShowTerminal),
    },
    CommandSpec {
        name: "New Terminal",
        aliases: "terminal shell new tab pty",
        shortcut: "Ctrl+Shift+`",
        action: || Box::new(NewTerminal),
    },
    CommandSpec {
        name: "Debug",
        aliases: "debug debugger start debugging breakpoint attach +d erl_debugger app phx.server",
        shortcut: "",
        action: || Box::new(DebugApp),
    },
    CommandSpec {
        name: "Debug: Continue",
        aliases: "resume continue run debugger paused process",
        shortcut: debug_keys::CONTINUE,
        action: || Box::new(DebugContinue),
    },
    CommandSpec {
        name: "Debug: Resume All Processes",
        aliases: "resume all continue every paused process debugger",
        shortcut: "",
        action: || Box::new(DebugResumeAll),
    },
    CommandSpec {
        name: "Debug: Pause",
        aliases: "pause suspend break process debugger",
        shortcut: debug_keys::PAUSE,
        action: || Box::new(DebugPause),
    },
    CommandSpec {
        name: "Debug: Step Over",
        aliases: "step over next line debugger",
        shortcut: debug_keys::STEP_OVER,
        action: || Box::new(DebugStepOver),
    },
    CommandSpec {
        name: "Debug: Step Into",
        aliases: "step into function call debugger",
        shortcut: debug_keys::STEP_INTO,
        action: || Box::new(DebugStepInto),
    },
    CommandSpec {
        name: "Debug: Step Out",
        aliases: "step out return caller debugger",
        shortcut: debug_keys::STEP_OUT,
        action: || Box::new(DebugStepOut),
    },
    CommandSpec {
        name: "Debug: Run to Cursor",
        aliases: "run to cursor line continue until debugger",
        shortcut: debug_keys::RUN_TO_CURSOR,
        action: || Box::new(DebugRunToCursor),
    },
    CommandSpec {
        name: "Debug: Stop",
        aliases: "stop debugging end session kill app vm debugger",
        shortcut: debug_keys::STOP,
        action: || Box::new(DebugStop),
    },
    CommandSpec {
        name: "Toggle Debugger on Launch",
        aliases: "debug debugger +d erl_debugger enable_on_launch attach running app without restart setting launch flag",
        shortcut: "",
        action: || Box::new(ToggleDebugOnLaunch),
    },
    CommandSpec {
        name: "Debug: Detach",
        aliases: "detach debugger resume everyone restore modules keep running",
        shortcut: "",
        action: || Box::new(DebugDetach),
    },
    CommandSpec {
        name: "Toggle Breakpoint",
        aliases: "breakpoint add remove set clear line debugger",
        shortcut: debug_keys::TOGGLE_BREAKPOINT,
        action: || Box::new(ToggleBreakpoint),
    },
    CommandSpec {
        name: "Remove All Breakpoints",
        aliases: "clear delete all breakpoints debugger",
        shortcut: "",
        action: || Box::new(ClearAllBreakpoints),
    },
    CommandSpec {
        name: "Show Debug",
        aliases: "debug panel tool window paused processes call stack variables",
        shortcut: debug_keys::SHOW_DEBUG,
        action: || Box::new(ShowDebug),
    },
    CommandSpec {
        name: "Evaluate Selection",
        aliases: "eval evaluate expression run code selection line repl inline result running app iex scratch",
        shortcut: "Ctrl+Shift+Enter",
        action: || Box::new(EvaluateSelection),
    },
    CommandSpec {
        name: "Apply Suggested Fix",
        aliases: "quick fix error warning diagnostic typo did you mean explain plain words learn",
        shortcut: "Alt+Enter",
        action: || Box::new(ApplySuggestedFix),
    },
    CommandSpec {
        name: "Focus Editor",
        aliases: "back to editor escape return focus code vim",
        shortcut: "Esc",
        action: || Box::new(FocusEditor),
    },
    CommandSpec {
        name: "Keys for This View",
        aliases: "keyboard shortcuts keys help cheat sheet bindings keymap ? vim",
        shortcut: "Ctrl+K Ctrl+S",
        action: || Box::new(KeysForThisView),
    },
    CommandSpec {
        name: "Evaluate: Choose Target…",
        aliases: "evaluation target running app iex session scratch vm node where eval runs",
        shortcut: "",
        action: || Box::new(ChooseEvaluationTarget),
    },
    CommandSpec {
        name: "Trace Calls",
        aliases: "trace function calls arguments returns exceptions timing record dbg tracer",
        shortcut: "",
        action: || Box::new(TraceCalls),
    },
    CommandSpec {
        name: "Stop Tracing",
        aliases: "trace stop calls end tracing",
        shortcut: "",
        action: || Box::new(StopTracing),
    },
    CommandSpec {
        name: "Show Calls",
        aliases: "trace calls panel traced function arguments returns",
        shortcut: "",
        action: || Box::new(ShowCalls),
    },
    CommandSpec {
        name: "Run Configurations…",
        aliases: "run configuration launch config env environment phx.server iex custom",
        shortcut: "",
        action: || Box::new(RunConfigurations),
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
        name: "Move to Trash",
        aliases: "delete remove trash recycle bin file folder rm",
        shortcut: "Del (in Files)",
        action: || Box::new(DeleteEntry),
    },
    CommandSpec {
        name: "Delete Permanently…",
        aliases: "delete remove forever rm -rf file folder skip trash recycle bin",
        shortcut: "Shift+Del (in Files)",
        action: || Box::new(DeletePermanently),
    },
    CommandSpec {
        name: "Undo Move to Trash",
        aliases: "undo delete restore trash recycle bin put back file folder",
        shortcut: "Ctrl+Z (in Files)",
        action: || Box::new(UndoDelete),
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
        name: "Elixir Toolchain…",
        aliases: "toolchain doctor install elixir erlang otp setup path version asdf mise homebrew",
        shortcut: "",
        action: || Box::new(ToolchainDoctor),
    },
    CommandSpec {
        name: "Theme: Light",
        aliases: "appearance colour color scheme bright",
        shortcut: "",
        action: || Box::new(ThemeLight),
    },
    CommandSpec {
        name: "Theme: Dark",
        aliases: "appearance colour color scheme night",
        shortcut: "",
        action: || Box::new(ThemeDark),
    },
    CommandSpec {
        name: "Theme: Follow System",
        aliases: "appearance colour color scheme auto os",
        shortcut: "",
        action: || Box::new(ThemeSystem),
    },
    CommandSpec {
        name: "Zoom In",
        aliases: "font size bigger larger text scale",
        shortcut: "Ctrl+=",
        action: || Box::new(ZoomIn),
    },
    CommandSpec {
        name: "Zoom Out",
        aliases: "font size smaller text scale",
        shortcut: "Ctrl+-",
        action: || Box::new(ZoomOut),
    },
    CommandSpec {
        name: "Reset Zoom",
        aliases: "font size default actual text scale",
        shortcut: "Ctrl+0",
        action: || Box::new(ZoomReset),
    },
    CommandSpec {
        name: "Open Settings File",
        aliases: "preferences configuration options font theme",
        shortcut: "Ctrl+,",
        action: || Box::new(OpenSettingsFile),
    },
    CommandSpec {
        name: "Open Keymap File",
        aliases: "keyboard shortcuts key bindings rebind keys",
        shortcut: "",
        action: || Box::new(OpenKeymapFile),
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
        name: "Split Editor Right",
        aliases: "split vertical side by side group vsplit vsp pane",
        shortcut: group_keys::SPLIT_RIGHT,
        action: || Box::new(SplitRight),
    },
    CommandSpec {
        name: "Split Editor Down",
        aliases: "split horizontal below group sp pane",
        shortcut: "Ctrl+K Ctrl+\\",
        action: || Box::new(SplitDown),
    },
    CommandSpec {
        name: "Focus Group Left",
        aliases: "editor group pane window move cursor",
        shortcut: "Ctrl+K Left",
        action: || Box::new(FocusGroupLeft),
    },
    CommandSpec {
        name: "Focus Group Right",
        aliases: "editor group pane window move cursor",
        shortcut: "Ctrl+K Right",
        action: || Box::new(FocusGroupRight),
    },
    CommandSpec {
        name: "Focus Group Above",
        aliases: "editor group pane window up move cursor",
        shortcut: "Ctrl+K Up",
        action: || Box::new(FocusGroupUp),
    },
    CommandSpec {
        name: "Focus Group Below",
        aliases: "editor group pane window down move cursor",
        shortcut: "Ctrl+K Down",
        action: || Box::new(FocusGroupDown),
    },
    CommandSpec {
        name: "Focus First Group",
        aliases: "editor group pane window 1",
        shortcut: "Ctrl+1",
        action: || Box::new(FocusGroup1),
    },
    CommandSpec {
        name: "Focus Second Group",
        aliases: "editor group pane window 2",
        shortcut: "Ctrl+2",
        action: || Box::new(FocusGroup2),
    },
    CommandSpec {
        name: "Focus Third Group",
        aliases: "editor group pane window 3",
        shortcut: "Ctrl+3",
        action: || Box::new(FocusGroup3),
    },
    CommandSpec {
        name: "Move Tab to Group Left",
        aliases: "editor group pane move left",
        shortcut: group_keys::MOVE_LEFT,
        action: || Box::new(MoveTabToGroupLeft),
    },
    CommandSpec {
        name: "Move Tab to Group Right",
        aliases: "editor group pane move right",
        shortcut: group_keys::MOVE_RIGHT,
        action: || Box::new(MoveTabToGroupRight),
    },
    CommandSpec {
        name: "Move Tab to Group Above",
        aliases: "editor group pane move up",
        shortcut: "",
        action: || Box::new(MoveTabToGroupUp),
    },
    CommandSpec {
        name: "Move Tab to Group Below",
        aliases: "editor group pane move down",
        shortcut: "",
        action: || Box::new(MoveTabToGroupDown),
    },
    CommandSpec {
        name: "Close Group",
        aliases: "editor group pane split close window",
        shortcut: "",
        action: || Box::new(CloseGroup),
    },
    CommandSpec {
        name: "Close Other Groups",
        aliases: "editor groups panes splits only unsplit window",
        shortcut: "",
        action: || Box::new(CloseOtherGroups),
    },
    CommandSpec {
        name: "Reset Group Sizes",
        aliases: "editor groups panes splits equal even size",
        shortcut: "",
        action: || Box::new(ResetGroupSizes),
    },
    CommandSpec {
        name: "Close Other Tabs",
        aliases: "close others editors buffers",
        shortcut: "",
        action: || Box::new(CloseOtherTabs),
    },
    CommandSpec {
        name: "Close Tabs to the Left",
        aliases: "close left editors buffers",
        shortcut: "",
        action: || Box::new(CloseTabsToLeft),
    },
    CommandSpec {
        name: "Close Tabs to the Right",
        aliases: "close right editors buffers",
        shortcut: "",
        action: || Box::new(CloseTabsToRight),
    },
    CommandSpec {
        name: "First Tab",
        aliases: "go to first editor buffer",
        shortcut: "",
        action: || Box::new(FirstTab),
    },
    CommandSpec {
        name: "Last Tab",
        aliases: "go to last editor buffer",
        shortcut: "",
        action: || Box::new(LastTab),
    },
    CommandSpec {
        name: "Pin Tab",
        aliases: "pin unpin keep editor buffer",
        shortcut: "",
        action: || Box::new(PinTab),
    },
    CommandSpec {
        name: "Toggle Line Numbers",
        aliases: "show hide gutter line numbers editor view",
        shortcut: "",
        action: || Box::new(ToggleLineNumbers),
    },
    CommandSpec {
        name: "Toggle Whitespace",
        aliases: "show hide render whitespace spaces tabs editor view",
        shortcut: "",
        action: || Box::new(ToggleWhitespace),
    },
    CommandSpec {
        name: "Toggle Indent Guides",
        aliases: "show hide indentation guides editor view",
        shortcut: "",
        action: || Box::new(ToggleIndentGuides),
    },
    CommandSpec {
        name: "Toggle Inline Diagnostics",
        aliases: "show hide errors warnings squiggles underline problems editor view",
        shortcut: "",
        action: || Box::new(ToggleInlineDiagnostics),
    },
    CommandSpec {
        name: "Toggle Soft Wrap",
        aliases: "word wrap line wrap editor view",
        shortcut: "",
        action: || Box::new(ToggleSoftWrap),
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
        name: "Export Diagnostics…",
        aliases: "help bug report issue support zip logs system info",
        shortcut: "",
        action: || Box::new(ExportDiagnostics),
    },
    CommandSpec {
        name: "What's New and Shortcuts",
        aliases: "help welcome keys keyboard cheat sheet release notes first run",
        shortcut: "",
        action: || Box::new(WhatsNew),
    },
    CommandSpec {
        name: "Quit",
        aliases: "exit close app",
        shortcut: "Ctrl+Q",
        action: || Box::new(Quit),
    },
];

#[cfg(test)]
mod tests {
    use super::{COMMANDS, default_bindings, mac_label};
    use gpui_kit::generate_list_of_all_registered_actions;

    /// macOS application-menu actions: bound to Cmd+H etc. by `macos::init` and reached
    /// from the menu bar; there is nothing to hide on other systems.
    const MENU_ONLY: &[&str] = &[
        "iridis::HideApp",
        "iridis::HideOtherApps",
        "iridis::ShowAllApps",
    ];

    /// Every Iridis action is reachable from the keyboard: it has a default binding or a
    /// palette entry (Ctrl/Cmd+Shift+P), which is itself bound (B-07, ADR 0454).
    #[test]
    fn every_action_is_reachable_by_keyboard() {
        let palette: Vec<&str> = COMMANDS.iter().map(|c| (c.action)().name()).collect();
        let mut bindings = default_bindings();
        bindings.extend(crate::file_tree::bindings());
        let bound: Vec<&str> = bindings.iter().map(|b| b.action().name()).collect();
        assert!(bound.contains(&"iridis::CommandPalette"));
        let missing: Vec<&str> = generate_list_of_all_registered_actions()
            .map(|a| a.name)
            .filter(|n| n.starts_with("iridis::"))
            .filter(|n| !palette.contains(n) && !bound.contains(n) && !MENU_ONLY.contains(n))
            .collect();
        assert!(
            missing.is_empty(),
            "no key binding or palette entry: {missing:?}"
        );
    }

    /// The shortcut the palette shows for a command is a default binding of its keys, to
    /// that command's action (or to the editor's own action it forwards to).
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn palette_shortcuts_are_the_default_bindings() {
        let mut bindings = default_bindings();
        bindings.extend(crate::file_tree::bindings());
        let chords = |b: &gpui_kit::KeyBinding| -> Vec<String> {
            b.keystrokes()
                .iter()
                .map(|k| crate::keymap::format_keys(std::slice::from_ref(k), false))
                .collect()
        };
        // "Shift+Alt+F" and "Alt+Shift+F" are the same chord.
        let norm = |c: &str| -> String {
            let mut parts: Vec<&str> = c.split('+').collect();
            let key = parts.pop().unwrap_or("");
            parts.sort_unstable();
            parts.push(key);
            parts.join("+").to_uppercase()
        };
        for c in COMMANDS.iter().filter(|c| !c.shortcut.is_empty()) {
            let keys = c.shortcut.split(" (").next().unwrap_or("");
            let want: Vec<String> = keys.split(' ').map(norm).collect();
            let name = (c.action)().name();
            let hit = bindings.iter().any(|b| {
                let got: Vec<String> = chords(b).iter().map(|c| norm(c)).collect();
                got == want
                    && (b.action().name() == name || !b.action().name().starts_with("iridis::"))
            });
            assert!(hit, "{}: no default binding for {}", c.name, c.shortcut);
        }
    }

    /// Evaluate Selection's key (ADR 0646) is bound once, in no other context, and is
    /// none of the editor's own Enter keys (Enter, Shift+Enter, Ctrl/Cmd+Enter).
    #[test]
    fn evaluate_selection_has_its_own_key() {
        let mut bindings = default_bindings();
        bindings.extend(crate::file_tree::bindings());
        let key = |b: &gpui_kit::KeyBinding| {
            crate::keymap::format_keys(b.keystrokes(), cfg!(target_os = "macos"))
        };
        let want = bindings
            .iter()
            .find(|b| b.action().name() == "iridis::EvaluateSelection")
            .map(key)
            .expect("bound");
        let same: Vec<&str> = bindings
            .iter()
            .filter(|b| key(b) == want)
            .map(|b| b.action().name())
            .collect();
        assert_eq!(same, ["iridis::EvaluateSelection"], "{want}");
        for editor in ["Enter", "Shift+Enter", "Ctrl+Enter", "↩", "⇧↩", "⌘↩"] {
            assert_ne!(want, editor);
        }
    }

    /// Ctrl/Cmd+Z undoes a delete only while Files has the keyboard; in the editor it stays
    /// the editor's own text undo (ADR 1092): no binding outside the tree's context takes
    /// the key, and Undo Move to Trash is bound nowhere else.
    #[test]
    fn undo_in_files_and_undo_in_the_editor_never_cross() {
        let mut bindings = default_bindings();
        bindings.extend(crate::file_tree::bindings());
        let keys = |b: &gpui_kit::KeyBinding| crate::keymap::format_keys(b.keystrokes(), false);
        let ctx = |b: &gpui_kit::KeyBinding| b.predicate().map(|p| p.to_string());
        let undo: Vec<_> = bindings
            .iter()
            .filter(|b| b.action().name() == "iridis::UndoDelete")
            .map(|b| (keys(b), ctx(b)))
            .collect();
        assert_eq!(undo, [("Ctrl+Z".to_owned(), Some("FileTree".to_owned()))]);
        let takers: Vec<_> = bindings
            .iter()
            .filter(|b| keys(b) == "Ctrl+Z" && ctx(b).as_deref() != Some("FileTree"))
            .map(|b| (b.action().name(), ctx(b)))
            .collect();
        assert!(takers.is_empty(), "Ctrl+Z bound outside Files: {takers:?}");
        // Delete Permanently is a separate, deliberate key.
        assert!(
            bindings
                .iter()
                .any(|b| b.action().name() == "iridis::DeletePermanently"
                    && keys(b) == "Shift+Del"
                    && ctx(b).as_deref() == Some("FileTree"))
        );
    }

    /// No two default bindings of one context share keys (a later one would shadow).
    #[test]
    fn default_bindings_do_not_collide() {
        let mut bindings = default_bindings();
        bindings.extend(crate::file_tree::bindings());
        let mut seen: Vec<(String, String, &str)> = Vec::new();
        for b in &bindings {
            let keys = crate::keymap::format_keys(b.keystrokes(), false);
            let ctx = b.predicate().map(|p| p.to_string()).unwrap_or_default();
            if let Some((_, _, other)) = seen.iter().find(|(k, c, _)| *k == keys && *c == ctx) {
                panic!("{keys} in {ctx:?}: {other} and {}", b.action().name());
            }
            seen.push((keys, ctx, b.action().name()));
        }
    }

    #[test]
    fn mac_labels_follow_the_macos_bindings() {
        for (win, mac) in [
            ("Ctrl+P", "⌘P"),
            ("Ctrl+Shift+P", "⇧⌘P"),
            ("Ctrl+K Ctrl+I", "⌘K ⌘I"),
            ("Ctrl+Tab", "⌃Tab"),
            ("Ctrl+Shift+Tab", "⌃⇧Tab"),
            ("Ctrl+Space", "⌃Space"),
            ("Shift+Alt+F5", "⌥⇧F5"),
            ("Alt+Left", "⌃-"),
            ("Del (in Files)", "⌘⌫ (in Files)"),
            ("Shift+Del (in Files)", "⌥⌘⌫ (in Files)"),
            ("Ctrl+Z (in Files)", "⌘Z (in Files)"),
            ("F12", "F12"),
            ("Ctrl+/", "⌘/"),
            // Xcode's debugger keys (ADR 0555).
            ("Control+Ctrl+Y", "⌃⌘Y"),
            ("Control+Ctrl+C", "⌃⌘C"),
            ("Ctrl+\\", "⌘\\"),
            // Editor groups (ADR 0776).
            ("Control+Ctrl+\\", "⌃⌘\\"),
            ("Ctrl+K Ctrl+\\", "⌘K ⌘\\"),
            ("Ctrl+K Left", "⌘K ←"),
            ("Control+Ctrl+Left", "⌃⌘←"),
            ("Ctrl+1", "⌘1"),
            ("Ctrl+.", "⌘."),
            ("Ctrl+Shift+.", "⇧⌘."),
            ("Ctrl+Shift+Enter", "⇧⌘↩"),
            ("Esc", "⎋"),
            ("", ""),
        ] {
            assert_eq!(mac_label(win), mac, "{win}");
        }
    }

    #[test]
    fn every_palette_shortcut_has_a_mac_label() {
        for c in COMMANDS {
            let l = mac_label(c.shortcut);
            assert!(!l.contains("Ctrl") && !l.contains("Alt"), "{}: {l}", c.name);
        }
    }
}
