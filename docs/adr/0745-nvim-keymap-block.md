# 0745 — The import is one delimited block near the top of keymap.txt; re-import replaces only it; unticked rows stay in it as comments

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0454 (keymap.txt), 0678, 0746, 0749

## Context
The ticket says: "The result is a delimited block in keymap.txt; re-import replaces only
that block." keymap.txt holds GPUI bindings and Vim lines (ADR 0678). Later lines win, and
the user's own lines must keep winning over an import.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Append at the end | same | simple | imported lines beat the user's own | wrong precedence |
| B. A separate file (`nvim-import.txt`) | one more read at startup | two files to explain | same | a new file format |
| C. One block right after the header and its leading comments, between `# >>> Imported from Neovim` and `# <<< End of the Neovim import` | same | one file; the user can read, edit or delete the block | each mapping has a comment with its desc and origin | an edited block is replaced on re-import (said in its first line) |

## Decision
C. `report::block` writes:
- the BEGIN line ("Re-importing replaces this block; your own lines below it win");
- a summary line;
- the leader line and the `set` lines (ADR 0746);
- for each ticked mapping, a comment (`# Find Files (Root Dir) · LazyVim`) and its lines;
- then `# Not imported (turned off in the report):` with the unticked rows commented out
  (`# nmap <leader>fe ToggleNavigator`), so they are one deletion of `# ` away;
- the END line.

`report::put_block` places the block in the file:
- an existing block is replaced where it is;
- otherwise the block goes after the header and the comment lines that follow it;
- with no file, the block goes into the keymap template;
- a file whose first line is not `iridis-keymap 1` is refused, because Iridis ignores such a
  file, and adding a header would turn its other lines on;
- a BEGIN with no END is refused.

The save reads the file again just before writing, in case it changed while the report was
open, and writes it atomically (temp file and rename).

## Reasoning
1. Performance: nothing new at startup.
2. Developer experience: one file. A re-import is safe and repeatable.
3. UI polish: the block reads as documentation of where each line came from.

## Consequences
GPUI's keymap parser skips every line in the block: comments, `let`, `set` and map
commands. A test in ide-ui checks this on all three fixtures (`imported_blocks_apply_cleanly`).

## How to overrule
Change `BEGIN`/`END` and the placement in `report.rs`; keep the old markers recognised for a
release.
