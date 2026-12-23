# 0750 — LazyVim's leader mappings: 43.8 % land on an Iridis action (80 % asked); the rest name the Iridis features they need

**Status:** accepted, with the acceptance lowered (lead decision below)
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0744, 0748; C-09b, B-07

## Context
V-02's acceptance says: "at least 80 % of LazyVim's leader mappings land on an action.
Report the exact number and the list of misses." It also says to map only to actions that
exist and never to invent one.

## Research
`crates/ide-nvim/tests/data/lazyvim/coverage.golden` counts the stock LazyVim starter's
leader mappings in normal or visual mode, as Neovim 0.13.0 reported them. That covers 162
distinct keys, including the default extras (snacks picker, bufferline, noice, persistence,
flash, grug-far, trouble, todo-comments).

| Result | Keys | Share |
|---|---|---|
| On an Iridis action, the same command | 48 | 29.6 % |
| On an Iridis action, the nearest command (≈) | 23 | 14.2 % |
| **On an Iridis action, in all** | **71** | **43.8 %** |
| Imported as keys Vim mode runs (`:marks`, `<C-w>v` …) | 6 | 3.7 % |
| Not imported | 85 | 52.5 % |

The translator recognised every one of the 85 misses: each names a missing Iridis feature,
and none says "runs Lua code". By what Iridis lacks:

| Missing in Iridis | Keys |
|---|---|
| Toggles: line numbers, relative numbers, wrap, diagnostics, inlay hints, indent guides, spelling, zen/zoom, conceal, animations, dimming, smooth scroll, tabline, treesitter highlight, mini.pairs | 17 |
| Notification history (noice, snacks notifier) | 7 |
| Pickers: highlights, man pages, autocmds, icons, jumps, todo comments | 7 |
| bufferline tab management: pin, close left/right/others/invisible/non-pinned, pick | 7 (with `<leader>bo`) |
| Git stage/reset hunk and buffer (C-09b) | 5 |
| Git log, file history and blame line | 4 + 2 blame (C-09b) |
| GitHub issues and pull requests | 4 |
| Tab moves: first, last, close others | 3 |
| Command and search history pickers | 3 |
| Sessions: restore, restore last, don't save (Iridis restores itself) | 3 |
| lazy.nvim and LazyVim windows (Lazy, changelog, plugin spec) | 3 |
| Code lens (Expert has none) | 2 |
| Open on the git host (browse/copy URL) | 2 |
| TODO comments list (Trouble) | 2 |
| Scratch buffers | 2 |
| Syntax inspector | 2 |
| Alternate file `:e #` | 2 |
| Each one key: git stash, undo tree, rename file from the editor, picker resume, help pages, current-file fuzzy lines, profiler highlights, find config file | 8 |

The full list, key by key, is in `coverage.golden`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Map the misses to near actions anyway (toggles → Settings, notifications → Log Folder) | same | — | the user gets keys that do something unrelated | breaks "never invent"; misleads |
| B. Add the missing actions in V-02 | — | touches the editor, tabs and git (B-07 and C-09b's lanes) | — | out of scope, and conflicts with running work |
| C. Map honestly, and report the number and the misses grouped by missing feature | same | the coverage golden tracks progress | the report says why for each key | the acceptance target is missed |

## Decision
C. The import maps only to existing actions. Approximations are counted separately and
marked in the report. The coverage golden is the tracking number: when C-09b lands blame and
staging, and the tab and toggle commands exist, the rules flip from miss to action and the
golden shows the rise.

## Reasoning
1. Performance: not affected.
2. Developer experience: one golden says where Iridis stands against LazyVim, and which
   feature would move it most.
3. UI polish: a user sees "git blame comes with C-09b", not a silently wrong key.

## Consequences
Missing targets, ordered by how many LazyVim keys each would land, proposed as follow-ups
for the lead:
1. Editor toggles as actions (line numbers, relative numbers, wrap, inlay hints, indent
   guides, diagnostics, zen): 17 keys. Relative numbers and soft wrap need the editor (B-07's
   lane).
2. C-09b's blame, stage, reset and log: 11 keys. The rules exist already as misses that name
   C-09b.
3. Tab commands (Close Other Tabs, Close Tabs to the Left/Right, First/Last Tab, Pin Tab):
   10 keys.
4. A notification history: 7 keys.
5. Pickers (open tabs, recent files, command history, resume, current-file lines, jumps,
   TODOs): 10 keys. Open tabs and recent files would also turn 6 approximations into exact
   matches.
6. GitHub view, open on git host, git stash, undo tree, scratch buffers, code lens: 12 keys.

With 1-3 alone, coverage would be (71 + 38) / 162 = 67 %. With 1-6, (71 + 67) / 162 = 85 %.
The remaining keys (Neovim's own windows, sessions, highlights and man pages) have no place in
Iridis.

## How to overrule
- Lower the acceptance to the measured number.
- Or choose option A for some groups. Add approximation rules in `table.rs` and bless the
  goldens.

## Lead decision (2026-12-23, V-02 merge)

The split ticket is B-08 (renamed from B-07, which is the themes ticket).

V-02 merges at the measured 71 / 162 (43.8 %). The 80 % target is replaced by "every LazyVim
leader key either lands on an Iridis action or is reported with the feature it needs", which
V-02 meets: no key was dropped for lack of understanding. Option A (nearest-action rules for
more groups) is rejected: a key that does something other than what the tester's muscle memory
expects is worse than an honest "not in Iridis yet" row, above all for a tester new to Elixir.

Follow-ups, in the alpha queue (ADR 0711):
- Group 3 (tab commands) and the group 1 toggles that map to existing settings go into B-08,
  which owns tabs and splits. Relative numbers, soft wrap and zen are B-08 stretch items.
- Group 2 lands with C-09b: the rules already name C-09b, so its actions only need the ids.
- Groups 4-6 stay post-alpha.

Expected after B-08 and C-09b: about 67 %. Re-measure `lazyvim/coverage.golden` in the
hardening window and record the number in the release notes.
