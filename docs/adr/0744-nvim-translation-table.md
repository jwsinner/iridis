# 0744 — Translation: keys come over as keys; Lua and plugin commands go through an ordered rule table to existing actions; the rest is skipped with a reason

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0678, 0681, 0685, 0740, 0743, 0750

## Context
The ticket says:
- key-to-key mappings come over directly;
- Lua callbacks and plugin commands go through a translation table covering Telescope,
  fzf-lua, snacks, neo-tree, nvim-tree, oil, mini.files, vim.lsp.buf/diagnostic, gitsigns,
  fugitive, trouble, conform, neotest, toggleterm and Comment;
- untranslatable mappings are skipped with a reason;
- a mapping may only target an action that exists in `actions.rs`, never an invented one.

## Research
- A mapping's facts are its rhs, its desc, and for a Lua callback its source path, first
  lines and string upvalues (ADR 0741). Most LazyVim callbacks are one-line wrappers such as
  `function() Snacks.picker.files() end` or `LazyVim.pick("files")`, where the upvalue
  `files` is the only clue. lazy.nvim's stubs (`lazy/core/handler/keys.lua`, always `expr`)
  stand for the spec's real rhs, which the dump has.
- Descriptions are consistent across LazyVim, kickstart and plugins ("Stage Hunk",
  "Toggle Line Numbers", "Git Blame Line"), so they make a good last resort.
- V-01 cannot run Lua, Vim script, `<expr>` maps, `v:lua`, `<SID>` or `<Plug>`. Its `<C-w>`
  handler reads the next key's character, so `<C-w><C-h>` does nothing while `<C-w>h`
  works. `:e #` (the alternate file) would open a file named `#`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Map by desc only | trivial | short table | wrong for custom descs | mis-maps |
| B. A table keyed by plugin, with per-plugin parsers | same | many parsers | same | breaks when plugins change their internals |
| C. One ordered rule list over normalized facts: `=words` match the Ex command's words, `~words` match the desc's words, anything else matches a squashed substring of rhs, qualified function names, upvalues and the callback's body; the first match wins | microseconds per map | the table is data (`table.rs`); rules show their order | an approximation carries a note ("≈ …") | ordering matters: "look-alikes" sit at the top |

## Decision
C. Each rule maps to one of three targets:
- an action, optionally with a visual-mode action, and optionally marked as an
  approximation with its reason;
- keys Vim mode runs (`:marks<CR>`);
- a known miss with its reason, which names the missing Iridis feature ("git blame comes
  with C-09b …").

Every action target is checked against the app's list at translation time. A rule whose
action is missing in this build says so, never maps.

The order of `classify`:
1. `<Esc>` stays Iridis's.
2. `expr` maps are skipped (with special reasons for the `gj`/`gk` and `n`/`N` helpers),
   unless a miss rule says more; lazy.nvim's stubs are not `expr`.
3. Rules.
4. Remaining Lua callbacks are skipped: "runs Lua code from X".
5. `<Nop>`, `<Plug>`, `<C-g>u`, `v:lua`/`<SID>` and Ex segments that are scripts (`:lua`,
   `:call`, `:execute`, `:norm`) are skipped.
6. An Ex command Vim mode does not have is skipped: "runs :Telescope, which Iridis does not
   have".
7. What remains is keys. `<Cmd>x<CR>` becomes `:x<CR>` in normal mode only. `<C-w><C-x>`
   becomes `<C-w>x`.

Keys are written in Iridis's notation: `<C-h>`, `<M-j>` for Alt, `<lt>`, `<Space>`. The
leader is written as `<leader>`. The local leader is written as its key, because V-01 has no
local leader.

Conflicts become row notes:
- the same keys as one of Vim mode's defaults: "same as Iridis's default" or "replaces
  Iridis's default ShowFiles";
- an IDE key that Vim mode leaves to the IDE (Ctrl+P, Ctrl+S, Ctrl+/ outside macOS), when
  the action differs: "takes these keys from the IDE's Go to File";
- the user's own keymap.txt line: "your own keymap.txt line 12 maps these keys too, and
  wins".

## Reasoning
1. Performance: the table is a static slice, and LazyVim's 401 maps translate in under a
   millisecond.
2. Developer experience: adding a plugin is one line. The goldens show exactly what changed,
   and the coverage golden counts it (ADR 0750).
3. UI polish: every skipped row says why, in words a Neovim user knows, and approximations
   say what Iridis does instead.

## Consequences
- An approximation is ticked by default but marked. Examples:
  - Buffers → Go to File;
  - quickfix → Problems;
  - colorschemes → Toggle Theme;
  - Mason → Toolchain Doctor;
  - profiler → About Performance.
- The table must be kept in step with new Iridis actions. When C-09b adds blame and staging,
  its rules change from misses to actions.

## How to overrule
Edit `crates/ide-nvim/src/table.rs`. A rule can be made stricter by removing an
approximation, which makes it a miss.
