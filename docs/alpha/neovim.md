# Neovim user? Start here

> **Status:** draft for the founder's review (N-01, ADR 0702; Vim mode rows updated by
> V-01). Keys marked *Vim mode* need Vim mode turned on (below). Keys marked *coming with
> the Neovim import* need V-02. Everything else works in this build.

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
| Your own `init.lua` mappings and leader | *Coming with the Neovim import (V-02):* "Import from Neovim…" reads your config through `nvim --headless` and writes the result as plain lines in your keymap |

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
| `<leader>ca` (code actions) | **Refactor This**: Ctrl+. (⌘.). Lists the refactorings that apply at the cursor. |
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

## The space leader

In Vim mode, Space is the leader, with LazyVim's defaults: `<leader>ff` files,
`<leader>/` search, `<leader>e` the tree, `<leader>ca` code actions, `<leader>cr` rename,
`<leader>cf` format, `<leader>bd` close the tab, `<leader>t…` tests and `<leader>d…` the
debugger. Add your own in the keymap file in Vim notation (`nmap <leader>ff QuickOpen`).
Importing your Neovim config is *coming with the Neovim import (V-02)*.

Today, the keymap file holds your own bindings: Command Palette → **Open Keymap File**.
One line per binding: `<keys> <action> [context]`. For example:

```
secondary-e QuickOpen
ctrl-k ctrl-t ToggleTheme
secondary-p none
```

Here `secondary-` is Cmd on macOS and Ctrl elsewhere, and `none` unbinds the keys. The
file lists every action name. Changes apply at the next launch.

## New to Elixir too?

- **File → New Project → Learn Elixir** creates a small project with eight exercises
  (pattern matching, pipes, structs, a GenServer, and optionally a Phoenix route). Each
  is a failing test. Make it pass, and TESTS counts "N of 8 solved".
- **The macro viewer**: Ctrl+Shift+X (⇧⌘X) shows what `use` or a macro call expands to.
- **The runtime view** (Show Runtime in the palette) shows the running app's supervision
  tree and processes.

## Tests

| neotest | In Iridis |
|---|---|
| Run the nearest test | The ▷ in the gutter, or **Run Test at Cursor** (palette) |
| Run the file | **Run Tests in Current File** (palette) |
| Open the output | Click a failed test. **TEST RESULTS** shows the assertion's left and right values with the difference highlighted, an "In plain words" note for common errors, and the stack with your frames clickable. |
