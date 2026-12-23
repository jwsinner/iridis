# 0827 — Nineteen git actions with stable ids (palette, menus, keymap.txt, Neovim import); LazyVim's git leader keys now land on them: 82 of 162 (50.6 %), up from 71 (43.8 %)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b, V-02 · **Related:** ADRs 0744 (translation table), 0750 (LazyVim coverage)

## Context
ADR 0750 listed 11 LazyVim leader keys that missed because Iridis had no git write or
history actions (`<leader>ghs`, `ghr`, `ghS`, `ghR`, `ghu`, `ghb`, `ghB`, `gb`, `gl`,
`gf`, …). C-09b adds those actions; the import should map them, and the coverage golden
must be re-blessed.

## Research
- Action ids are what keymap.txt and the Neovim import name; they must not change once
  shipped. Names follow the palette's verbs: `StageHunk`, `UnstageHunk`, `DiscardHunk`,
  `StageFile`, `UnstageFile`, `DiscardFile`, `StageAll`, `UnstageAll`, `GitCommit`,
  `GitAmend`, `ToggleBlame`, `BlameLine`, `SwitchBranch`, `CreateBranch`, `GitFetch`,
  `GitPull`, `GitPush`, `GitLog`, `FileHistory`.
- No default shortcuts: the common git chords collide with B-08's tab keys and V-01's Vim
  keys; the palette and the CHANGES buttons are the default path.
- LazyVim's git keys come as gitsigns calls (`stage_hunk`, `reset_hunk`, `undo_stage_hunk`,
  `stage_buffer`, `reset_buffer`, `blame_line`), snacks pickers (`git_log`,
  `git_log_file`, `git_log_line`, `git_branches`) and `toggle_current_line_blame`.
  `undo_stage_hunk` unstages the last hunk staged; `UnstageHunk` unstages the hunk at the
  cursor: an approximation (≈). `blame_line` opens a popup; `BlameLine` opens the commit
  view: ≈. fugitive command lines (`:Gitsigns stage …`, `:Git add`) stay misses naming the
  missing feature (a git command line).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. 19 stable action ids; table rules for gitsigns/snacks/fugitive code and descriptions; approximations marked ≈** | — | Imported keys do what they say | — | ≈ rows explain the difference |
| B. Map only exact equivalents | — | Fewer working keys | — | — |

## Decision
**A.** Actions in `actions.rs` (palette names "Git: …"); rules in
`crates/ide-nvim/src/table.rs`. Goldens re-blessed with `IRIDIS_BLESS=1`; only git rows
changed (LazyVim, kickstart, init.vim fixtures).

**LazyVim coverage:** 82 of 162 leader mappings (50.6 %) land on an action, up from 71
(43.8 %): 56 the same command (34.6 %), 26 nearest (16.0 %); 6 as keys; 74 not imported
(45.7 %), each naming the missing feature.

## Consequences
- B-08 also re-blesses `coverage.golden` (tab commands); the lead merges both (this
  branch changes only git rows).
- 80 % (V-02's aim) still needs features outside C-09b (ADR 0750's list minus git).

## How to overrule
Rename an action only with an alias in keymap.txt's reader.
