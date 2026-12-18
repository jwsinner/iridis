# 0362 — Format on save: off by default, format then save once, 5 s deadline, only Ctrl+S

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-07, under spec §13.0 · **Tickets:** C-07, D-04 (stale tests on save)

## Context
C-07 asks for format on save as a setting, default off, trusted only, with a defined order
against the save and against D-04's "run stale tests on save" (no double test runs; the
saved file must contain the formatted text).

## Decision
1. **Setting** `format.on_save on|off` in `settings.txt`, default **off**; palette command
   "Toggle Format on Save". Read off the UI thread at startup. Settings writes from
   different features now go through `Settings::update(f)` (read-modify-write under one
   lock) so the test runner's and the formatter's toggles cannot overwrite each other's
   keys.
2. **Order: format, then save once.** Ctrl+S on a trusted `.ex`/`.exs`/`.heex` tab with the
   setting on starts a format (ADR 0360 route) and, whatever its outcome, saves that file
   afterwards. The formatted text is applied to the buffer first (ADR 0361), so the one
   save writes it, and the one `Saved` event triggers D-04's stale-test run once, on the
   formatted file.
3. **Failure never blocks saving.** On a syntax error, missing dependency, plugin not
   compiled, timeout or a buffer changed meanwhile, the file is saved as typed and the
   status bar says "Saved without formatting: …" (that notice replaces the save's own
   "Saved x"). Success says "Saved x, formatted (N changes, Expert)".
   The save runs at the end of the effect cycle that applied the edit (`defer_in`): the
   document adopts the editor's text from the edit event delivered then, and a save in the
   same cycle wrote the text from before the format (found in the GUI run: the tab stayed
   dirty after "Saved").
4. **Deadline 5 s** for the whole format on save (the runner is stopped at the deadline).
   Typing during the wait wins: the plan is not applied (version check) and the current
   text is saved.
5. **A Ctrl+S is never lost.** A new format (say Format Document right after Ctrl+S)
   replaces the one in flight; if that one was going to save, its file is saved first, as
   typed.
6. **Only the explicit save formats.** Save All, save-before-run and the close/quit prompts
   do not: they save many files or happen as a side effect, where a slow or
   failing formatter would surprise. Untrusted folders: Ctrl+S saves without formatting
   (G9).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Format, then save once (chosen)** | One write, one test run | Saved file is formatted | One notice |
| B. Save, format, save again | Two writes; D-04 would run tests twice (or need suppression) | Disk briefly unformatted | Two notices |
| C. Format in the save job (on disk) | No buffer update; editor out of sync | — | — |
| D. Default on | — | Surprising on projects without a formatter config | — |
| E. Format on Save All too | N formats in parallel; slow saves | Surprise on unrelated files | — |

## Consequences
- A save can take up to 5 s longer when the formatter is slow (the runner booting before
  Expert is ready, ~0.35–1.5 s); the status bar shows the outcome.
- D-04 needs no change: it still listens for `Saved`.

## How to overrule
Change `ON_SAVE_DEADLINE` or `save_command` in `crates/ide-ui/src/workspace_format.rs`.
