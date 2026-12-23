# Neovim user? Start here

> **Status:** draft for the founder's review (N-01, ADR 0702; Vim mode rows updated by
> V-01, the Neovim import by V-02, splits by B-08). Keys marked *Vim mode* need Vim mode turned on
> (below). Everything else works in this build.

Iridis is an Elixir IDE with the usual IDE keys by default. This page maps the things
you do in Neovim to where they are in Iridis. Keys are written for Windows and Linux,
with macOS in brackets. On macOS, Cmd takes the place of Ctrl in most shortcuts.

**Two keys to remember:**
- **Ctrl+Shift+P (⇧⌘P)** opens the Command Palette. Every command is in it, with its
  key if it has one.
- **`?`** opens *Keys for This View*, which lists what works where the focus is. In the
  editor, press **Ctrl+K Ctrl+S (⌘K ⌘S)** instead, because `?` there types a `?` (or, in
  Vim mode, searches backward). In Vim mode, **Space ?** opens it too, with Vim's keys
  first.

## Modal editing

| You do | In Iridis |
|---|---|
| Normal, insert and visual modes, motions, operators, text objects, `.` repeat, registers, macros, `:w` | **Vim mode**: run **Toggle Vim Mode** in the palette, say yes to "Use Vim keys?" on the first-run sheet, or put `editor.vim on` in settings.txt. Off by default. The status bar shows the mode. Elixir gets `ie`/`ae` for `do … end`. See [vim-mode.md](vim-mode.md) for the list. |
| `jk` to leave insert mode, `nmap`-style mappings | **Vim mode**: `imap jk <Esc>`, `nmap <leader>x Action` and the other map commands go in the keymap file (below) |
| Your own `init.lua` mappings, leader and options | **Import from Neovim…** in the palette (or the first-run sheet's link). It runs your Neovim headless, after asking and showing the exact command, with downloads blocked, your config folder kept as it was, and a 10-second limit. Or it reads init.lua or init.vim without running anything. You tick what to keep, and it goes into your keymap as one block you can re-import. See [Importing your Neovim config](#importing-your-neovim-config). |

## Telescope

| Telescope | In Iridis |
|---|---|
| `find_files` | **Go to File**: Ctrl+P (⌘P). Fuzzy, over the project's files. |
| `live_grep` | **Find in Project**: Ctrl+Shift+F (⇧⌘F). Regex, case and whole-word toggles, with include and exclude globs. |
| `lsp_document_symbols` and `lsp_workspace_symbols` | **Go to Symbol**: Ctrl+Shift+O or Ctrl+T (⇧⌘O or ⌘T). Modules, functions and macros in the project. |
| `commands` | **Command Palette**: Ctrl+Shift+P (⇧⌘P), or F1 |
| `diagnostics` | **Problems**: Ctrl+Shift+M (⇧⌘M). Every file's diagnostics, grouped by file. |
| `<leader><space>` (buffers) | The tabs, which Ctrl+Tab and Ctrl+Shift+Tab cycle through; `gt`/`gT`, `]b`/`[b` and `:bn`/`:bp` in Vim mode. In Vim mode `<leader><space>` is Go to File, as in LazyVim. |

## LSP actions

Iridis runs Expert (the Elixir language server) for you. It needs no setup.

| Neovim | In Iridis |
|---|---|
| `gd` (definition) | F12, or `gd` in Vim mode |
| `gr` (references) | Shift+F12, or `gr` in Vim mode |
| `K` (hover) | Ctrl+K Ctrl+I (⌘K ⌘I), or hold the mouse over a name, or `K` in Vim mode |
| `[d` and `]d` (diagnostics) | Hover a squiggle to read the diagnostic, with a plain-language explanation for common Elixir errors. Use **Problems** (Ctrl+Shift+M) to go through them in order. In Vim mode, `]d` and `[d` go to the next and previous problem in the file. |
| A code action that fixes a typo | **Apply Suggested Fix**: Alt+Enter (⌥↩). It applies the fix the compiler suggested (`String.upcse` → `String.upcase`, a missing alias, `_unused`). |
| `<leader>rn` (rename) | Shift+F6, or F2 in the editor. Previewed across the project, and applied as one undo step. |
| `<leader>ca` (code actions) | **Refactor This**: Ctrl+. (⌘.). Lists the quick fixes for the diagnostics on the cursor's line first (Iridis's and Expert's, each marked certain or likely), then the refactorings that apply at the cursor. Each fix opens a preview first, and applies as one undo step. |
| `vim.diagnostic.open_float` on an error, then hunting for the line | **Go to Suspect**: F4. Opens the line to look at for the error at the cursor, the last failed test, or the last error in the run output, terminal or console, with the fixes in a card. Each suspect says whether it is certain (the compiler or runtime said so) or likely (and why). |
| Jump back with `Ctrl-o` | **Navigate Back**: Alt+Left (⌃-) |
| Format with conform or `vim.lsp.buf.format` | **Format Document**: Shift+Alt+F (⇧⌥F), with `mix format` and your `.formatter.exs` |

## The file tree (neo-tree, nvim-tree, oil)

| You do | In Iridis |
|---|---|
| Toggle the tree | **Toggle Navigator**: Ctrl+B (⌘B). **Show Files**: Ctrl+Shift+E (⇧⌘E) focuses it. |
| Move and open | Arrow keys; Enter opens; Right and Left expand and collapse |
| Rename and delete | F2 and Delete (⌘⌫ on macOS). Delete asks first. |
| Reveal the current file | **Reveal Active File in Tree** (palette) |
| `j` and `k` in the tree | Not yet: Vim mode covers the editor. Use the arrow keys. |

## The terminal

| You do | In Iridis |
|---|---|
| `:terminal` or toggleterm | **Show Terminal**: Ctrl+\` on every OS. **New Terminal**: Ctrl+Shift+\` |
| `iex -S mix` in a split | Open a terminal and run it there. **Recompile in IEx**: Ctrl+Alt+R (⌘⌥R) sends `recompile` to an idle `iex>` prompt. |
| Send a line to the REPL | **Evaluate Selection**: Ctrl+Shift+Enter (⇧⌘↩) runs the selection in the running app or IEx, and shows the result inline |

Keys typed in the terminal go to the shell, `?` included.

## Windows and splits

| Neovim | In Iridis |
|---|---|
| `:vsp`, `:sp`, `<C-w>v`, `<C-w>s` | **Split Editor Right**: Ctrl+\ (⌃⌘\). **Split Editor Down**: Ctrl+K Ctrl+\ (⌘K ⌘\). In Vim mode, the Vim keys and commands too. Each split is an editor group with its own tabs; a file open in two groups shares its text and undo. |
| `<C-w>h/j/k/l`, `<C-w>w` | **Focus Group Left/Right/Above/Below**: Ctrl+K and an arrow (⌘K and an arrow), or Ctrl+1/2/3 (⌘1/2/3). The Vim keys in Vim mode. |
| `<C-w>q`, `<C-w>o`, `<C-w>=` | Close the tab (the group closes with its last tab), **Close Other Groups**, **Reset Group Sizes** (or double-click a divider) |
| `<C-w>H/J/K/L` (move a window) | **Move Tab to Group Left/Right**: Ctrl+Alt+Left/Right (⌃⌘←/→), or drag the tab to a group or an edge |
| bufferline's close others / left / right, pin | **Close Other Tabs**, **Close Tabs to the Left/Right**, **Pin Tab**: in the palette and the tab's right-click menu |
| `:set number!`, `:set list!`, `:set wrap!` | **Toggle Line Numbers**, **Toggle Whitespace**, **Toggle Soft Wrap**, plus **Toggle Indent Guides** and **Toggle Inline Diagnostics**. Kept after a restart. There is no relative line number toggle yet. |

## The space leader

In Vim mode, Space is the leader, with LazyVim's defaults: `<leader>ff` files,
`<leader>/` search, `<leader>e` the tree, `<leader>ca` code actions, `<leader>cr` rename,
`<leader>cf` format, `<leader>bd` close the tab, `<leader>t…` tests and `<leader>d…` the
debugger. Add your own in the keymap file in Vim notation (`nmap <leader>ff QuickOpen`).
To bring your own Neovim mappings, run **Import from Neovim…** (below).

Today, the keymap file holds your own bindings: Command Palette → **Open Keymap File**.
One line per binding: `<keys> <action> [context]`. For example:

```
secondary-e QuickOpen
ctrl-k ctrl-t ToggleTheme
secondary-p none
```

Here `secondary-` is Cmd on macOS and Ctrl elsewhere, and `none` unbinds the keys. The
file lists every action name. Changes apply at the next launch.


## Importing your Neovim config

Command Palette → **Import from Neovim…**. Nothing is saved until you click Save.

- **Run Neovim** (recommended). Iridis runs `nvim --headless` with your config, so the
  mappings plugins make come over too: LazyVim's, Telescope's, gitsigns', and your LSP
  `on_attach` keys. Downloads are blocked during the run, and the report lists any plugin
  that tried. If anything writes into your config folder, it is put back. After 10 seconds
  it gives up and reads your init.lua instead.
- **Read init.lua**, **Paste Config…** or **Open File…** run nothing. They read
  `vim.keymap.set`, `map`/`nnoremap`, the leader, `vim.opt`/`set` and LazyVim
  `keys = { … }` from the file and the files it requires.

The report shows each mapping and what it becomes:
- an Iridis action ("Find Files" → Go to File), with ≈ when it is the nearest Iridis has
  ("Buffers" → Go to File, since there is no open-tabs picker yet);
- keys, as written (`<C-h>` → `<C-w>h`, `jk` → `<Esc>`, `:noh`);
- skipped, with the reason. Plugins Iridis has no counterpart for say which feature is
  missing ("git blame comes with C-09b").

It notes where a mapping replaces one of Vim mode's defaults or takes a key from the IDE
(Ctrl+P). Untick what you don't want. The block goes near the top of keymap.txt, so your own
lines below it still win. Run the import again after changing your Neovim config; it replaces
only that block.

Options: `shiftwidth`, `ignorecase`/`smartcase`, `hlsearch`, `incsearch`, `wrapscan`,
`clipboard` and `timeoutlen` come over as `set` lines. `number`, `relativenumber`, `wrap`,
`tabstop`, `expandtab`, `scrolloff` and `cursorline` are shown with what Iridis does instead.

On a stock LazyVim, 97 of its 162 leader keys land on an Iridis action (68 exact and 29
nearest), and 3 more come over as keys (measured 2026-12-23). The window and split keys
(`<leader>-`, `<leader>|`, `<leader>wd`), bufferline's tab commands, the git keys (blame,
stage, unstage and discard hunks, log) and the line number, wrap, whitespace, indent and
diagnostics toggles are actions. The rest need features Iridis does not have yet: other UI
toggles, notification history, GitHub pull requests and issues, a TODO list, command
history and some pickers. The report lists each one.

## New to Elixir too?

- **File → New Project → Learn Elixir** creates a small project with nine exercises
  (pattern matching, pipes, structs, a GenServer, a supervisor you crash from the
  supervision graph, and optionally a Phoenix route). Each is a failing test. Make it
  pass, and TESTS counts "N of 9 solved".
- **The macro viewer**: Ctrl+Shift+X (⇧⌘X) shows what `use` or a macro call expands to.
- **The runtime view** (Show Runtime in the palette) shows the running app's supervision
  tree and processes, as a list or as a graph you can search, filter and rearrange.

## Tests

| neotest | In Iridis |
|---|---|
| Run the nearest test | The ▷ in the gutter, or **Run Test at Cursor** (palette) |
| Run the file | **Run Tests in Current File** (palette) |
| Open the output | Click a failed test. **TEST RESULTS** shows the assertion's left and right values with the difference highlighted, an "In plain words" note for common errors, and the stack with your frames clickable. |
