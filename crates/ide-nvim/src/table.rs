//! The translation table (ADR 0743): what common Neovim plugins' mappings do, as Iridis
//! actions.
//!
//! A rule matches a mapping's **facts** ([`crate::translate`]): the Ex command it runs
//! (`<Cmd>Telescope find_files<CR>`), the code of its Lua callback (`Snacks.picker.files()`,
//! the function name behind `vim.lsp.buf.rename`, the picker name kept by
//! `LazyVim.pick("files")`), and its `desc`. Needles are compared after [`squash`]: lower
//! case, no spaces or parentheses, double quotes as single ones, so `nav_hunk("next")` and
//! `nav_hunk 'next'` are one needle.
//!
//! - `=word…`: the Ex command starts with these words (`=telescope find_files`, `=git`).
//! - `~words`: the description contains these words (the last resort).
//! - anything else: the callback's code or the command line contains it.
//!
//! Rules are tried in order, so specific ones come first. Every action named here exists in
//! `crates/ide-ui/src/actions.rs` (a test in ide-ui checks); a rule with no action is a
//! known feature Iridis does not have yet, with the reason the report shows.

/// What a rule maps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// An Iridis action (in visual mode, `visual` when given).
    Action {
        /// The action's name.
        action: &'static str,
        /// The one for visual mode, when another.
        visual: Option<&'static str>,
        /// Not the same thing, but the nearest (shown in the report).
        approx: Option<&'static str>,
    },
    /// Keys Vim mode runs (an Ex command V-01 has).
    Keys(&'static str),
    /// A known feature with no Iridis equivalent yet.
    Missing(&'static str),
}

/// One rule.
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    /// Any of these matches (`=cmd words`, `~desc words`, else a code substring).
    pub needles: &'static [&'static str],
    /// What a match becomes.
    pub to: To,
}

const fn a(action: &'static str) -> To {
    To::Action {
        action,
        visual: None,
        approx: None,
    }
}

const fn av(action: &'static str, visual: &'static str) -> To {
    To::Action {
        action,
        visual: Some(visual),
        approx: None,
    }
}

const fn approx(action: &'static str, why: &'static str) -> To {
    To::Action {
        action,
        visual: None,
        approx: Some(why),
    }
}

const fn miss(why: &'static str) -> To {
    To::Missing(why)
}

const fn r(needles: &'static [&'static str], to: To) -> Rule {
    Rule { needles, to }
}

/// Lower case, no whitespace or parentheses, `"` as `'`.
pub fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '(' && *c != ')')
        .map(|c| {
            if c == '"' {
                '\''
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

const OPEN_TABS: &str =
    "Go to File: Iridis has no picker over open tabs yet (the tab bar lists them)";
const RECENT: &str = "Go to File: Iridis has no recent-files list yet";
const BLAME_LINE: &str =
    "opens the commit that last changed the line (message and diff), not a popup";
const LOG_LINE: &str = "opens the commit that last changed the line, not the line's whole log";
const UNDO_STAGE: &str = "unstages the hunk at the cursor, not the last one staged";

/// The rules, most specific first.
pub const RULES: &[Rule] = &[
    // --- Things that look like a match below but are not -------------------------------
    // Git (C-09b; ADR 0827): the line's log and blame before the plain log and blame.
    r(
        &["snacks.picker.git_log_line"],
        approx("BlameLine", LOG_LINE),
    ),
    r(
        &["toggle_current_line_blame"],
        approx(
            "ToggleBlame",
            "shows the blame of every line in a gutter, not the cursor line's at its end",
        ),
    ),
    r(
        &[
            "~blame line",
            "snacks.git.blame_line",
            "blame_line",
            "=gitsigns blame_line",
        ],
        approx("BlameLine", BLAME_LINE),
    ),
    r(
        &[
            "~blame buffer",
            "~git blame",
            "gs.blame",
            "gitsigns.blame",
            "=git blame",
            "=gitsigns blame",
            "=gblame",
        ],
        a("ToggleBlame"),
    ),
    r(
        &[
            "snacks.picker.git_log_file",
            "=telescope git_bcommits",
            "builtin.git_bcommits",
            "=fzflua git_bcommits",
        ],
        a("FileHistory"),
    ),
    r(
        &[
            "snacks.picker.git_log",
            "=telescope git_commits",
            "builtin.git_commits",
            "=fzflua git_commits",
            "=gclog",
            "=git log",
        ],
        a("GitLog"),
    ),
    r(
        &[
            "snacks.picker.git_branches",
            "builtin.git_branches",
            "=telescope git_branches",
            "=fzflua git_branches",
        ],
        a("SwitchBranch"),
    ),
    r(
        &[
            "snacks.picker.git_stash",
            "builtin.git_stash",
            "=telescope git_stash",
        ],
        miss("Iridis has no git stash view"),
    ),
    r(
        &["snacks.picker.gh_", "=octo"],
        miss("Iridis has no GitHub pull request or issue view"),
    ),
    r(
        &["snacks.gitbrowse", "=gbrowse", "gitlinker"],
        miss("Iridis cannot open a file on the git host yet"),
    ),
    // Tab commands (B-08).
    r(
        &[
            "snacks.bufdelete.other",
            "=bufonly",
            "=bufferlinecloseothers",
            "=%bd|e#",
        ],
        a("CloseOtherTabs"),
    ),
    r(&["=bufferlinecloseleft"], a("CloseTabsToLeft")),
    r(&["=bufferlinecloseright"], a("CloseTabsToRight")),
    r(&["=bufferlinetogglepin"], a("PinTab")),
    r(
        &["=bufferlinegroupclose ungrouped"],
        approx(
            "CloseOtherTabs",
            "closes the other tabs that are not pinned (this one stays)",
        ),
    ),
    r(
        &[
            "snacks.bufdelete.invisible",
            "=bufferlinegroupclose",
            "=bufferlinepick",
            "=bufferlinemove",
            "=bufferlinesort",
        ],
        miss("bufferline's tab management has no Iridis equivalent"),
    ),
    // Editor toggles (B-08), before snacks.toggle's catch-all below.
    r(
        &["~toggle line numbers", "=set nu!", "=set number!"],
        a("ToggleLineNumbers"),
    ),
    r(
        &["~toggle wrap", "~toggle soft wrap", "=set wrap!"],
        a("ToggleSoftWrap"),
    ),
    r(
        &["~toggle indent guides", "~toggle indent"],
        a("ToggleIndentGuides"),
    ),
    r(&["~toggle whitespace", "=set list!"], a("ToggleWhitespace")),
    r(
        &["~toggle diagnostics"],
        approx(
            "ToggleInlineDiagnostics",
            "hides the underlines in the text; the gutter and Problems still show them",
        ),
    ),
    r(
        &[
            "~toggle relative number",
            "=set rnu!",
            "=set relativenumber!",
        ],
        miss("Iridis has no relative line numbers yet"),
    ),
    r(
        &[
            "~toggle auto format",
            "~toggle autoformat",
            "~toggle format on save",
        ],
        approx("ToggleFormatOnSave", "Format on Save, for every file"),
    ),
    r(
        &["~dark background", "~toggle background"],
        a("ToggleTheme"),
    ),
    r(
        &["~keywordprg"],
        approx(
            "ShowHover",
            "Iridis shows the hover docs (Neovim runs keywordprg)",
        ),
    ),
    r(
        &["snacks.toggle.profiler_highlights", "~profiler highlights"],
        miss("Neovim's profiler; Iridis's is About Performance"),
    ),
    r(
        &[
            "snacks.profiler.toggle",
            "snacks.profiler.scratch",
            "snacks.toggle.profiler'",
            "~toggle profiler",
        ],
        approx(
            "AboutPerformance",
            "About Performance is Iridis's own profiler view",
        ),
    ),
    r(
        &["=e #", "=edit #", "=e#", "=b#", "=b #", "=buffer #"],
        miss("Vim mode has no alternate file (:e #) yet"),
    ),
    r(
        &["persistence'.select", "persistence.select"],
        approx("OpenFolder", "Iridis reopens folders, not sessions"),
    ),
    r(
        &["noice.lsp'.scroll", "noice.lsp.scroll"],
        miss("scrolls Noice's LSP popups; Ctrl-f and Ctrl-b keep scrolling the editor"),
    ),
    r(&["~undo stage"], approx("UnstageHunk", UNDO_STAGE)),
    r(&["~stage hunk"], a("StageHunk")),
    r(&["~reset hunk"], a("DiscardHunk")),
    r(&["~stage buffer"], a("StageFile")),
    r(&["~reset buffer"], a("DiscardFile")),
    r(
        &[
            "builtin.grep_string",
            "snacks.picker.grep_word",
            "lazyvim.pick.grep_word",
            "=telescope grep_string",
            "=fzflua grep_cword",
            "=fzflua grep_cWORD",
            "=fzflua grep_visual",
        ],
        approx(
            "FindInProject",
            "Find in Project: type or paste the word (it does not search the word under the cursor yet)",
        ),
    ),
    r(
        &[
            "snacks.picker.grep_buffers",
            "=fzflua lines",
            "builtin.live_grepgrep_open_files",
            "grep_open_files=true",
        ],
        approx(
            "FindInProject",
            "Find in Project searches every file, not only the open ones",
        ),
    ),
    r(
        &[
            "snacks.picker.lines",
            "builtin.current_buffer_fuzzy_find",
            "=telescope current_buffer_fuzzy_find",
            "=fzflua blines",
            "=blines",
            "=lines",
        ],
        miss("Iridis has no fuzzy search in the current file; use / in Vim mode"),
    ),
    r(
        &[
            "~find config file",
            "builtin.find_filescwd=vim.fn.stdpath'config'",
            "stdpath'config'",
            "lazyvim.pick.config_files",
            "=telescope find_filescwd=~/.config/nvim",
        ],
        miss("searches your Neovim config files"),
    ),
    r(
        &[
            "snacks.picker.lsp_config",
            "=lspinfo",
            "=checkhealthlsp",
            "=checkhealth vim.lsp",
            "=lsp info",
        ],
        a("ExpertDetails"),
    ),
    r(&["=lsprestart", "=lsp restart"], a("RestartExpert")),
    // --- Pickers: files ---------------------------------------------------------------
    r(
        &[
            "builtin.find_files",
            "builtin.git_files",
            "=telescope find_files",
            "=telescope git_files",
            "=telescope fd",
            "=fzflua files",
            "=fzflua git_files",
            "=fzflua global",
            "fzf-lua'.files",
            "fzf-lua'.git_files",
            "snacks.picker.files",
            "snacks.picker.smart",
            "snacks.picker.git_files",
            "lazyvim.pick.files",
            "lazyvim.pick.auto",
            "lazyvim.pick.git_files",
            "minipick.builtin.files",
            "mini.pick'.builtin.files",
            "=pick files",
            "=files",
            "=gfiles",
            "=gitfiles",
            "=ctrlp",
            "=fzf",
        ],
        a("QuickOpen"),
    ),
    r(
        &[
            "builtin.oldfiles",
            "=telescope oldfiles",
            "=fzflua oldfiles",
            "snacks.picker.recent",
            "lazyvim.pick.oldfiles",
            "=history",
            "=ctrlpmru",
        ],
        approx("QuickOpen", RECENT),
    ),
    r(
        &[
            "builtin.buffers",
            "=telescope buffers",
            "=fzflua buffers",
            "snacks.picker.buffers",
            "minipick.builtin.buffers",
            "=pick buffers",
            "=buffers",
            "=ctrlpbuffer",
            "=bufferlinepick",
        ],
        approx("QuickOpen", OPEN_TABS),
    ),
    r(
        &[
            "snacks.picker.projects",
            "=telescope projects",
            "telescope'.extensions.projects",
        ],
        approx(
            "OpenFolder",
            "Open Folder: Iridis has no recent-projects picker yet",
        ),
    ),
    // --- Pickers: search --------------------------------------------------------------
    r(
        &[
            "builtin.live_grep",
            "=telescope live_grep",
            "=fzflua live_grep",
            "=fzflua grep",
            "=fzflua live_grep_native",
            "fzf-lua'.live_grep",
            "snacks.picker.grep",
            "lazyvim.pick.live_grep",
            "lazyvim.pick.grep",
            "minipick.builtin.grep",
            "=pick grep",
            "=rg",
            "=ag",
            "grug-far",
            "=grugfar",
            "spectre",
            "=spectre",
        ],
        a("FindInProject"),
    ),
    // --- Pickers: symbols, diagnostics, commands, keys ------------------------------
    r(
        &[
            "builtin.lsp_document_symbols",
            "builtin.lsp_workspace_symbols",
            "builtin.lsp_dynamic_workspace_symbols",
            "builtin.treesitter",
            "=telescope lsp_document_symbols",
            "=telescope lsp_workspace_symbols",
            "=telescope lsp_dynamic_workspace_symbols",
            "=fzflua lsp_document_symbols",
            "=fzflua lsp_workspace_symbols",
            "=fzflua lsp_live_workspace_symbols",
            "snacks.picker.lsp_symbols",
            "snacks.picker.lsp_workspace_symbols",
            "vim.lsp.buf.document_symbol",
            "vim.lsp.buf.workspace_symbol",
            "lazyvim.pick.lsp_document_symbols",
            "lazyvim.pick.lsp_dynamic_workspace_symbols",
        ],
        a("GoToSymbol"),
    ),
    r(
        &[
            "=trouble symbols",
            "=aerialtoggle",
            "=aerial",
            "aerial'.toggle",
            "=symbolsoutline",
            "=outline",
        ],
        a("ShowOutline"),
    ),
    r(
        &[
            "builtin.diagnostics",
            "=telescope diagnostics",
            "=fzflua diagnostics",
            "=fzflua diagnostics_document",
            "=fzflua diagnostics_workspace",
            "snacks.picker.diagnostics",
            "=trouble diagnostics",
            "=troubletoggle",
            "trouble'.toggle",
            "trouble'.open",
            "vim.diagnostic.setloclist",
            "vim.diagnostic.setqflist",
        ],
        a("ToggleProblems"),
    ),
    r(
        &[
            "builtin.commands",
            "=telescope commands",
            "=fzflua commands",
            "snacks.picker.commands",
            "minipick.builtin.commands",
            "=commands",
        ],
        a("CommandPalette"),
    ),
    r(
        &[
            "builtin.keymaps",
            "=telescope keymaps",
            "=fzflua keymaps",
            "snacks.picker.keymaps",
            "which-key'.show",
            "=whichkey",
            "=maps",
        ],
        a("KeysForThisView"),
    ),
    r(
        &[
            "snacks.picker.marks",
            "builtin.marks",
            "=telescope marks",
            "=fzflua marks",
            "=marks",
        ],
        To::Keys(":marks<CR>"),
    ),
    r(
        &[
            "snacks.picker.registers",
            "builtin.registers",
            "=telescope registers",
            "=fzflua registers",
            "=registers",
            "=reg",
        ],
        To::Keys(":registers<CR>"),
    ),
    // --- The built-in LSP -------------------------------------------------------------
    r(
        &[
            "builtin.lsp_references",
            "snacks.picker.lsp_references",
            "=telescope lsp_references",
            "=fzflua lsp_references",
            "vim.lsp.buf.references",
            "=trouble lsp",
            "=lspsaga finder",
            "=glance references",
        ],
        a("FindReferences"),
    ),
    r(
        &[
            "builtin.lsp_type_definitions",
            "snacks.picker.lsp_type_definitions",
            "vim.lsp.buf.type_definition",
            "=telescope lsp_type_definitions",
            "=fzflua lsp_typedefs",
        ],
        miss("Iridis has no Go to Type Definition yet"),
    ),
    r(
        &[
            "builtin.lsp_implementations",
            "snacks.picker.lsp_implementations",
            "vim.lsp.buf.implementation",
            "=telescope lsp_implementations",
            "=fzflua lsp_implementations",
        ],
        miss(
            "Iridis has no Go to Implementation yet (Elixir behaviours: use Go to Definition on the callback)",
        ),
    ),
    r(
        &[
            "snacks.picker.lsp_incoming_calls",
            "snacks.picker.lsp_outgoing_calls",
            "vim.lsp.buf.incoming_calls",
            "vim.lsp.buf.outgoing_calls",
        ],
        miss("Iridis has no call hierarchy yet"),
    ),
    r(
        &[
            "builtin.lsp_definitions",
            "snacks.picker.lsp_definitions",
            "snacks.picker.lsp_declarations",
            "=telescope lsp_definitions",
            "=fzflua lsp_definitions",
            "=fzflua lsp_declarations",
            "vim.lsp.buf.definition",
            "vim.lsp.buf.declaration",
            "=lspsaga goto_definition",
            "=lspsaga peek_definition",
        ],
        a("GoToDefinition"),
    ),
    r(
        &["vim.lsp.buf.signature_help"],
        miss("Iridis has no signature help popup yet"),
    ),
    r(
        &["vim.lsp.codelens", "vim.lsp.inlay_hint"],
        miss("Expert shows no code lenses or inlay hints in Iridis yet"),
    ),
    r(
        &["lazyvim.lsp.action.source", "source.organizeimports"],
        approx(
            "RefactorThis",
            "Refactor This lists the refactorings at the cursor (there are no source actions)",
        ),
    ),
    r(
        &[
            "vim.lsp.buf.hover",
            "=lspsaga hover_doc",
            "vim.diagnostic.open_float",
            "=lspsaga show_line_diagnostics",
        ],
        a("ShowHover"),
    ),
    r(
        &[
            "vim.lsp.buf.rename",
            "inc_rename",
            "=increname",
            "=lspsaga rename",
        ],
        a("RenameSymbol"),
    ),
    r(
        &[
            "vim.lsp.buf.code_action",
            "lazyvim.lsp.action",
            "=lspsaga code_action",
            "actions-preview",
            "=fzflua lsp_code_actions",
            "tiny-code-action",
        ],
        a("RefactorThis"),
    ),
    r(
        &[
            "vim.lsp.buf.format",
            "conform'.format",
            "lazyvim.format",
            "=format",
            "=conformformat",
            "=lspformat",
            "=neoformat",
            "=mixformat",
        ],
        av("FormatDocument", "FormatSelection"),
    ),
    r(
        &["vim.diagnostic.goto_next", "=lspsaga diagnostic_jump_next"],
        a("NextDiagnostic"),
    ),
    r(
        &["vim.diagnostic.goto_prev", "=lspsaga diagnostic_jump_prev"],
        a("PreviousDiagnostic"),
    ),
    r(
        &["vim.diagnostic.jumpcount=-", "vim.diagnostic.jump{count=-"],
        a("PreviousDiagnostic"),
    ),
    r(
        &[
            "vim.diagnostic.jumpcount=1",
            "vim.diagnostic.jump{count=1",
            "vim.diagnostic.jumpcount=vim.v.count1",
        ],
        a("NextDiagnostic"),
    ),
    // --- Git ----------------------------------------------------------------------------
    r(
        &[
            "nav_hunk'next'",
            "next_hunk",
            "=gitsigns next_hunk",
            "=gitsigns nav_hunk next",
        ],
        a("NextChange"),
    ),
    r(
        &[
            "nav_hunk'prev'",
            "prev_hunk",
            "=gitsigns prev_hunk",
            "=gitsigns nav_hunk prev",
        ],
        a("PreviousChange"),
    ),
    r(
        &["nav_hunk'first'", "nav_hunk'last'"],
        miss("Iridis has no first/last change jump; use ]h and [h"),
    ),
    r(&["undo_stage_hunk"], approx("UnstageHunk", UNDO_STAGE)),
    r(&["stage_hunk", "=gitsigns stage_hunk"], a("StageHunk")),
    r(&["reset_hunk", "=gitsigns reset_hunk"], a("DiscardHunk")),
    r(
        &["stage_buffer", "=gitsigns stage_buffer", "=gwrite"],
        a("StageFile"),
    ),
    r(
        &["reset_buffer", "=gitsigns reset_buffer", "=gread"],
        a("DiscardFile"),
    ),
    r(&["=git commit"], a("GitCommit")),
    r(&["=git push"], a("GitPush")),
    r(&["=git pull"], a("GitPull")),
    r(&["=git fetch"], a("GitFetch")),
    r(
        &[
            "=gitsigns stage",
            "=gitsigns reset",
            "=git add",
            "=git checkout",
        ],
        miss(
            "a fugitive or gitsigns command line; the Git: commands in the palette stage, discard and switch",
        ),
    ),
    r(&["blame", "=git blame", "=gblame"], a("ToggleBlame")),
    r(&["select_hunk"], miss("Iridis has no hunk text object yet")),
    r(
        &[
            "toggle_word_diff",
            "toggle_deleted",
            "toggle_signs",
            "toggle_linehl",
            "toggle_numhl",
        ],
        miss("Iridis has no setting for this gitsigns display yet"),
    ),
    r(
        &[
            "gitsigns.setqflist",
            "gitsigns.setloclist",
            "gitsigns'.setqflist",
        ],
        approx("ShowChanges", "Changes lists the changed files"),
    ),
    r(
        &[
            "preview_hunk",
            "diffthis",
            "=gdiffsplit",
            "=gvdiffsplit",
            "=gdiff",
            "=diffviewopen",
            "=diffview",
            "=gitsigns preview_hunk",
            "=gitsigns diffthis",
        ],
        a("OpenChanges"),
    ),
    r(
        &[
            "snacks.picker.git_diff",
            "snacks.picker.git_status",
            "builtin.git_status",
            "=telescope git_status",
            "=fzflua git_status",
            "snacks.lazygit",
            "=lazygit",
            "lazygit",
            "=neogit",
            "neogit'.open",
            "=git",
            "=g",
            "=gstatus",
        ],
        a("ShowChanges"),
    ),
    // --- File trees ---------------------------------------------------------------------
    r(
        &[
            "=neotree reveal",
            "=neotree float reveal",
            "=neotree left reveal",
            "reveal=true",
            "=nvimtreefindfile",
            "=nvimtreefindfiletoggle",
            "=nerdtreefind",
            "find_file",
        ],
        a("RevealActiveFile"),
    ),
    r(
        &["=neotree focus", "=nvimtreefocus", "=nerdtreefocus"],
        a("ShowFiles"),
    ),
    r(
        &[
            "=neotree",
            "neo-tree.command'.execute",
            "=nvimtreetoggle",
            "=nvimtreeopen",
            "nvim-tree.api'.tree.toggle",
            "nvim-tree.api'.tree.open",
            "=nerdtreetoggle",
            "=nerdtree",
            "snacks.explorer",
            "snacks.picker.explorer",
            "=chadopen",
            "=triggerfiletree",
        ],
        a("ToggleNavigator"),
    ),
    r(
        &[
            "=oil",
            "oil'.open",
            "oil.open",
            "minifiles.open",
            "mini.files'.open",
            "=ex",
            "=explore",
            "=lexplore",
            "=vexplore",
            "=sexplore",
            "=yazi",
            "yazi'.yazi",
        ],
        approx(
            "ShowFiles",
            "Show Files focuses the file tree (Iridis does not edit folders as buffers)",
        ),
    ),
    // --- Tests --------------------------------------------------------------------------
    r(
        &["strategy='dap'"],
        miss("debugging the nearest test: use Debug in the test gutter (DBG-08)"),
    ),
    r(
        &[
            "neotest'.run.run_last",
            "neotest.run.run_last",
            "=testlast",
            "=neotest run last",
        ],
        a("RerunLastTests"),
    ),
    r(
        &[
            "neotest'.run.runvim.fn.expand'%'",
            "neotest.run.runvim.fn.expand'%'",
            "=testfile",
            "=neotest run file",
            "run.runvim.fn.expand'%'",
        ],
        a("RunTestFile"),
    ),
    r(
        &[
            "neotest'.run.runvim.uv.cwd",
            "neotest'.run.runvim.loop.cwd",
            "run.runvim.uv.cwd",
            "run.runvim.loop.cwd",
            "=testsuite",
        ],
        a("RunAllTests"),
    ),
    r(
        &["neotest'.run.stop", "neotest.run.stop", "=neotest stop"],
        a("StopTestRun"),
    ),
    r(
        &[
            "neotest'.summary.toggle",
            "neotest.summary.toggle",
            "=neotest summary",
        ],
        a("ShowTests"),
    ),
    r(
        &[
            "neotest'.output.open",
            "neotest'.output_panel",
            "neotest.output.open",
            "neotest.output_panel",
            "=neotest output",
        ],
        a("ShowTestResults"),
    ),
    r(
        &["neotest'.watch.toggle", "neotest.watch"],
        approx(
            "ToggleStaleTests",
            "Run Stale Tests on Save reruns what a save affects (not a file watch)",
        ),
    ),
    r(
        &[
            "neotest'.run.run",
            "neotest.run.run",
            "=testnearest",
            "=neotest run",
            "=mixtest",
        ],
        a("RunTestAtCursor"),
    ),
    r(
        &["=testvisit"],
        miss("Iridis has no jump to the last test file"),
    ),
    // --- Debugger (nvim-dap) -----------------------------------------------------------
    r(
        &[
            "dap'.toggle_breakpoint",
            "dap.toggle_breakpoint",
            "=dapbreakpoint",
            "=daptogglebreakpoint",
        ],
        a("ToggleBreakpoint"),
    ),
    r(
        &["dap'.clear_breakpoints", "dap.clear_breakpoints"],
        a("ClearAllBreakpoints"),
    ),
    r(
        &["dap'.run_to_cursor", "dap.run_to_cursor"],
        a("DebugRunToCursor"),
    ),
    r(
        &["dap'.continue", "dap.continue", "=dapcontinue"],
        a("DebugContinue"),
    ),
    r(
        &["dap'.step_over", "dap.step_over", "=dapstepover"],
        a("DebugStepOver"),
    ),
    r(
        &["dap'.step_into", "dap.step_into", "=dapstepinto"],
        a("DebugStepInto"),
    ),
    r(
        &["dap'.step_out", "dap.step_out", "=dapstepout"],
        a("DebugStepOut"),
    ),
    r(&["dap'.pause", "dap.pause"], a("DebugPause")),
    r(
        &[
            "dap'.terminate",
            "dap.terminate",
            "dap'.disconnect",
            "=dapterminate",
        ],
        a("DebugStop"),
    ),
    r(
        &[
            "dapui'.toggle",
            "dapui.toggle",
            "dap-view",
            "=dapviewtoggle",
        ],
        a("ShowDebug"),
    ),
    // --- Terminal -----------------------------------------------------------------------
    r(&["=termnew", "=floatermnew"], a("NewTerminal")),
    r(
        &[
            "=toggleterm",
            "toggleterm",
            "snacks.terminal",
            "=terminal",
            "=term",
            "=floatermtoggle",
            "=floaterm",
        ],
        a("ShowTerminal"),
    ),
    // --- Comments -----------------------------------------------------------------------
    r(
        &[
            "comment.api'.toggle",
            "comment.api.toggle",
            "<plug>comment_toggle",
            "minicomment",
            "mini.comment",
            "=commentary",
            "=commenttoggle",
        ],
        a("ToggleComment"),
    ),
    // --- Tabs, buffers, files -----------------------------------------------------------
    r(
        &["=bufferlinecyclenext", "=bnext", "=bn", "=tabnext", "=tabn"],
        a("NextTab"),
    ),
    r(
        &[
            "=bufferlinecycleprev",
            "=bprevious",
            "=bprev",
            "=bp",
            "=bnext!",
            "=tabprevious",
            "=tabprev",
            "=tabp",
        ],
        a("PreviousTab"),
    ),
    r(
        &[
            "snacks.bufdelete",
            "mini.bufremove'.delete",
            "minibufremove.delete",
            "=bdelete",
            "=bd",
            "=bwipeout",
            "=bw",
            "=bufdel",
            "=bdelete!",
            "=tabclose",
            "=bd!",
        ],
        a("CloseTab"),
    ),
    r(&["=enew", "=tabnew", "=tabedit"], a("NewFile")),
    r(
        &["=tabfirst", "=tabfir", "=tabrewind", "=tabr"],
        a("FirstTab"),
    ),
    r(&["=tablast", "=tabl"], a("LastTab")),
    r(&["=tabonly", "=tabo"], a("CloseOtherTabs")),
    r(
        &["=tabmove", "=tabm"],
        miss("Iridis has no command for this tab move yet"),
    ),
    r(&["=w", "=write", "=update", "=up", "=w!"], a("Save")),
    r(
        &["=qa", "=qall", "=qa!", "=quitall", "=wqa", "=xa"],
        a("Quit"),
    ),
    r(
        &[
            "=nohlsearch|diffupdate|normal!<c-l>",
            "=noh",
            "=nohlsearch",
            "=nohl",
        ],
        To::Keys(":noh<CR>"),
    ),
    // --- Known plugins with no Iridis equivalent ---------------------------------------
    r(
        &[
            "=lazy",
            "snacks.picker.lazy",
            "lazyvim.news",
            "=lazyextras",
            "=lazyhealth",
        ],
        miss("lazy.nvim and LazyVim's own windows: Iridis has no plugins"),
    ),
    r(
        &["=mason", "=masoninstall"],
        approx(
            "ToolchainDoctor",
            "Iridis installs Expert itself; Toolchain Doctor checks Elixir, Erlang and the rest",
        ),
    ),
    r(
        &[
            "persistence",
            "=sessionmanager",
            "=autosession",
            "resession",
        ],
        miss("Iridis restores the last session itself"),
    ),
    r(
        &[
            "noice",
            "snacks.notifier",
            "snacks.picker.notifications",
            "=notifications",
            "notify'.dismiss",
        ],
        miss("Iridis has no notification history"),
    ),
    r(
        &[
            "snacks.zen",
            "=zenmode",
            "=twilight",
            "=goyo",
            "snacks.toggle.zoom",
            "=maximizertoggle",
        ],
        miss("Iridis has no zen or zoom mode yet"),
    ),
    r(&["snacks.scratch"], miss("Iridis has no scratch buffers")),
    r(
        &["snacks.profiler", "=profile"],
        miss("Neovim's profiler; Iridis's is About Performance"),
    ),
    r(
        &["snacks.words.jump", "illuminate"],
        miss("Iridis has no jump between highlighted references yet"),
    ),
    r(
        &["snacks.rename.rename_file", "=rename"],
        miss("Iridis renames files from the file tree (F2), not the editor, for now"),
    ),
    r(
        &["flash", "leap", "hop'.", "=hop", "mini.jump"],
        miss("jump plugins (flash, leap, hop) have no Iridis equivalent; Vim's f t / ? work"),
    ),
    r(
        &[
            "minisurround",
            "mini.surround",
            "nvim-surround",
            "=surround",
        ],
        miss("Iridis has no surround operator yet"),
    ),
    r(
        &[
            "miniai",
            "mini.ai",
            "snacks.scope",
            "treesitter-textobjects",
            "=tsplaygroundtoggle",
        ],
        miss("plugin text objects: Iridis has its own (ie/ae, i(, it …)"),
    ),
    r(
        &["minipairs", "autopairs"],
        miss("auto-pairs: Iridis's editor closes brackets itself"),
    ),
    r(
        &[
            "blink.cmp",
            "cmp.mapping",
            "'cmp'",
            "luasnip",
            "copilot",
            "codeium",
            "supermaven",
        ],
        miss("completion and snippet keys stay Iridis's (its completion menu handles them)"),
    ),
    r(
        &[
            "snacks.picker.help",
            "builtin.help_tags",
            "=telescope help_tags",
            "=fzflua helptags",
            "=helptags",
            "=help",
            "=h",
        ],
        miss("Neovim's help; Iridis's docs are in the hover and the Elixir guides"),
    ),
    r(
        &[
            "snacks.picker.undo",
            "=undotreetoggle",
            "=undotree",
            "=telescope undo",
        ],
        miss("Iridis has no undo tree"),
    ),
    r(
        &[
            "snacks.picker.qflist",
            "snacks.picker.loclist",
            "builtin.quickfix",
            "builtin.loclist",
            "=copen",
            "=lopen",
            "=trouble qflist",
            "=trouble loclist",
            "vim.fn.getqflist",
            "vim.fn.getloclist",
        ],
        approx(
            "ToggleProblems",
            "Iridis has no quickfix or location list; Problems lists the compile errors and diagnostics",
        ),
    ),
    r(
        &[
            "trouble'.prev",
            "=cprev",
            "=cprevious",
            "=lprev",
            "vim.cmd.cprev",
            "vim.cmd.lprev",
        ],
        approx(
            "PreviousDiagnostic",
            "Iridis has no quickfix list; this moves to the previous problem",
        ),
    ),
    r(
        &[
            "trouble'.next",
            "=cnext",
            "=lnext",
            "vim.cmd.cnext",
            "vim.cmd.lnext",
        ],
        approx(
            "NextDiagnostic",
            "Iridis has no quickfix list; this moves to the next problem",
        ),
    ),
    r(
        &[
            "snacks.picker.command_history",
            "snacks.picker.search_history",
            "builtin.command_history",
            "builtin.search_history",
            "=fzflua command_history",
        ],
        miss("Iridis has no command or search history picker"),
    ),
    r(
        &[
            "snacks.picker.resume",
            "builtin.resume",
            "=telescope resume",
            "=fzflua resume",
        ],
        miss("Iridis's pickers do not resume yet"),
    ),
    r(
        &[
            "snacks.picker.colorschemes",
            "builtin.colorscheme",
            "=telescope colorscheme",
            "=fzflua colorschemes",
        ],
        approx(
            "ToggleTheme",
            "Iridis has a light and a dark theme, no colour schemes",
        ),
    ),
    r(
        &[
            "todo-comments",
            "todo_comments",
            "=trouble todo",
            "=todotrouble",
            "=todotelescope",
            "=todoquickfix",
        ],
        miss("Iridis has no TODO comment list yet"),
    ),
    r(
        &[
            "snacks.picker",
            "builtin.",
            "=telescope",
            "=fzflua",
            "fzf-lua",
        ],
        miss("a picker Iridis has no equivalent for"),
    ),
    r(
        &[
            "vim.treesitter.inspect",
            "vim.show_pos",
            "=inspect",
            "=inspecttree",
            "=tsplayground",
        ],
        miss("Neovim's syntax inspector"),
    ),
    r(
        &["snacks.toggle", "=set spell!"],
        miss("Iridis has no setting for this toggle yet"),
    ),
    // --- Last resort: what the description says ------------------------------------
    r(&["~blame"], a("ToggleBlame")),
    r(
        &[
            "~find files",
            "~search files",
            "~find file",
            "~go to file",
            "~files (root dir)",
        ],
        a("QuickOpen"),
    ),
    r(
        &[
            "~live grep",
            "~grep",
            "~search by grep",
            "~search in project",
            "~find in files",
        ],
        a("FindInProject"),
    ),
    r(
        &["~recent files", "~recent", "~old files", "~oldfiles"],
        approx("QuickOpen", RECENT),
    ),
    r(
        &["~buffers", "~find existing buffers", "~switch buffer"],
        approx("QuickOpen", OPEN_TABS),
    ),
    r(
        &["~next diagnostic", "~next error", "~next warning"],
        a("NextDiagnostic"),
    ),
    r(
        &[
            "~prev diagnostic",
            "~previous diagnostic",
            "~prev error",
            "~previous error",
            "~prev warning",
            "~previous warning",
        ],
        a("PreviousDiagnostic"),
    ),
    r(
        &["~next hunk", "~next git change", "~next change"],
        a("NextChange"),
    ),
    r(
        &[
            "~prev hunk",
            "~previous hunk",
            "~previous git change",
            "~prev change",
        ],
        a("PreviousChange"),
    ),
    r(&["~diagnostics", "~problems"], a("ToggleProblems")),
    r(
        &["~keymaps", "~key maps", "~search keys"],
        a("KeysForThisView"),
    ),
    r(
        &[
            "~document symbols",
            "~workspace symbols",
            "~lsp symbols",
            "~goto symbol",
            "~symbols",
        ],
        a("GoToSymbol"),
    ),
    r(&["~code action"], a("RefactorThis")),
    r(&["~rename"], a("RenameSymbol")),
    r(&["~references"], a("FindReferences")),
    r(
        &["~goto definition", "~go to definition", "~definition"],
        a("GoToDefinition"),
    ),
    r(&["~hover"], a("ShowHover")),
    r(&["~format"], av("FormatDocument", "FormatSelection")),
    r(
        &["~explorer", "~file tree", "~file explorer"],
        a("ToggleNavigator"),
    ),
    r(&["~terminal"], a("ShowTerminal")),
    r(&["~comment"], a("ToggleComment")),
    r(&["~commands"], a("CommandPalette")),
];

/// The facts a rule is matched against (all [`squash`]ed).
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The Ex command a mapping runs, without `<Cmd>`/`:` and `<CR>` (`telescope find_files`).
    /// Words kept apart by single spaces, lower case.
    pub cmd: Option<String>,
    /// The callback's code, its qualified names and the command line, squashed.
    pub code: String,
    /// The description, lower case, `[S]earch [F]iles` as `search files`.
    pub desc: String,
}

impl Facts {
    fn has_cmd(&self, words: &str) -> bool {
        let Some(cmd) = &self.cmd else {
            return false;
        };
        let want: Vec<&str> = words.split_whitespace().collect();
        let got: Vec<&str> = cmd.split_whitespace().collect();
        // `=word` alone matches the command `word` exactly; more words match a prefix.
        if want.len() == 1 {
            return got.first() == Some(&want[0]) && (got.len() == 1 || squash_cmd_args(&got));
        }
        got.len() >= want.len() && got[..want.len()] == want[..]
    }

    fn matches(&self, needle: &str) -> bool {
        if let Some(words) = needle.strip_prefix('=') {
            let words = words.to_ascii_lowercase();
            // A needle with no spaces may also match the squashed command (`=nohlsearch|…`).
            return self.has_cmd(&words)
                || (!words.contains(' ')
                    && self.cmd.as_deref().map(squash).as_deref() == Some(&squash(&words)));
        }
        if let Some(words) = needle.strip_prefix('~') {
            return contains_words(&self.desc, words);
        }
        !self.code.is_empty() && self.code.contains(&squash(needle))
    }

    /// The first rule that matches.
    pub fn rule(&self) -> Option<&'static Rule> {
        RULES
            .iter()
            .find(|r| r.needles.iter().any(|n| self.matches(n)))
    }
}

/// A one-word command needle also matches the command with arguments for these: `:Neotree`
/// rules list their arguments separately, but `:Git` must not take `:Git blame`.
fn squash_cmd_args(got: &[&str]) -> bool {
    matches!(
        got.first().copied(),
        Some(
            "neotree"
                | "trouble"
                | "telescope"
                | "fzflua"
                | "toggleterm"
                | "oil"
                | "lazygit"
                | "format"
                | "conformformat"
                | "files"
                | "rg"
                | "ag"
                | "terminal"
                | "term"
                | "enew"
                | "tabnew"
                | "edit"
                | "floaterm"
        )
    ) || got.first().is_some_and(|c| c.starts_with("bufferline"))
}

/// Whether `hay` contains `words` as whole words, in order.
fn contains_words(hay: &str, words: &str) -> bool {
    let hay: Vec<&str> = hay
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let want: Vec<String> = words
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if want.is_empty() {
        return false;
    }
    hay.windows(want.len()).any(|w| w == want.as_slice())
}

/// Window commands a mapping's keys may be (after `<C-w><C-h>` became `<C-w>h`), as the
/// editor-group actions they are (B-08; ADR 0782): `<leader>|` → `<C-w>v` lands on Split
/// Editor Right.
pub const WINDOW: &[(&str, &str, Option<&str>)] = &[
    ("<C-w>v", "SplitRight", None),
    ("<C-w>s", "SplitDown", None),
    ("<C-w>S", "SplitDown", None),
    ("<C-w>h", "FocusGroupLeft", None),
    ("<C-w>j", "FocusGroupDown", None),
    ("<C-w>k", "FocusGroupUp", None),
    ("<C-w>l", "FocusGroupRight", None),
    (
        "<C-w>c",
        "CloseTab",
        Some("closes the group's tab; the group closes with its last tab"),
    ),
    (
        "<C-w>q",
        "CloseTab",
        Some("closes the group's tab; the group closes with its last tab"),
    ),
    ("<C-w>o", "CloseOtherGroups", None),
    ("<C-w>=", "ResetGroupSizes", None),
];

/// The editor-group action for keys that are one window command: (action, approximation).
pub fn window_action(keys: &str) -> Option<(&'static str, Option<&'static str>)> {
    WINDOW
        .iter()
        .find(|(k, _, _)| *k == keys)
        .map(|(_, a, why)| (*a, *why))
}

/// Every action the table names (ide-ui checks each one exists).
pub fn actions() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = RULES
        .iter()
        .flat_map(|r| match r.to {
            To::Action { action, visual, .. } => vec![Some(action), visual],
            _ => Vec::new(),
        })
        .flatten()
        .chain(WINDOW.iter().map(|(_, a, _)| *a))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Every Ex command line the table writes as keys (ide-ui checks Vim mode runs them).
pub fn ex_keys() -> Vec<&'static str> {
    RULES
        .iter()
        .filter_map(|r| match r.to {
            To::Keys(k) => Some(k),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(c: &str) -> Facts {
        Facts {
            cmd: Some(c.to_ascii_lowercase()),
            code: squash(c),
            desc: String::new(),
        }
    }

    fn code(c: &str) -> Facts {
        Facts {
            cmd: None,
            code: squash(c),
            desc: String::new(),
        }
    }

    fn action(f: &Facts) -> Option<&'static str> {
        match f.rule()?.to {
            To::Action { action, .. } => Some(action),
            _ => None,
        }
    }

    #[test]
    fn commands_callbacks_and_descriptions_match() {
        assert_eq!(action(&cmd("Telescope find_files")), Some("QuickOpen"));
        assert_eq!(action(&cmd("Neotree toggle")), Some("ToggleNavigator"));
        assert_eq!(action(&cmd("Neotree reveal")), Some("RevealActiveFile"));
        assert_eq!(action(&cmd("Git")), Some("ShowChanges"));
        // `:Git` alone is CHANGES; `:Git blame` is not taken by it (C-09b: the blame gutter).
        assert_eq!(action(&cmd("Git blame")), Some("ToggleBlame"));
        assert_eq!(
            action(&code("Snacks.picker.git_log_line()")),
            Some("BlameLine")
        );
        assert_eq!(
            action(&code("Snacks.picker.git_log_file()")),
            Some("FileHistory")
        );
        assert_eq!(action(&code("Snacks.picker.git_log()")), Some("GitLog"));
        assert_eq!(action(&cmd("Gitsigns stage_hunk")), Some("StageHunk"));
        assert_eq!(
            action(&cmd("Trouble diagnostics toggle")),
            Some("ToggleProblems")
        );
        assert_eq!(action(&cmd("w")), Some("Save"));
        assert_eq!(action(&cmd("wincmd h")), None);
        assert_eq!(
            action(&code("function() Snacks.picker.files() end")),
            Some("QuickOpen")
        );
        assert_eq!(action(&code("gs.nav_hunk(\"next\")")), Some("NextChange"));
        assert_eq!(
            action(&code("gitsigns.nav_hunk 'prev'")),
            Some("PreviousChange")
        );
        assert_eq!(
            action(&code(
                "function() require('neotest').run.run(vim.fn.expand('%')) end"
            )),
            Some("RunTestFile")
        );
        assert_eq!(
            action(&code("function() require('neotest').run.run() end")),
            Some("RunTestAtCursor")
        );
        assert_eq!(action(&code("vim.lsp.buf.rename")), Some("RenameSymbol"));
        let f = Facts {
            desc: "search files".into(),
            ..Facts::default()
        };
        assert_eq!(action(&f), Some("QuickOpen"));
        let f = Facts {
            desc: "file history".into(),
            ..Facts::default()
        };
        assert!(f.rule().is_none());
    }

    #[test]
    fn every_target_is_listed() {
        let a = actions();
        assert!(a.contains(&"QuickOpen") && a.contains(&"FormatSelection"));
        assert!(ex_keys().contains(&":marks<CR>"));
    }
}
