# 1220 — The Vim test simulator sends the editor's edits in the order the app does

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (simulator honesty) · **Related:** ADRs 0670, 1112, 1190, 1194

## Context
The Vim case tables, the CRLF rerun (ADR 1194) and the fuzz test drive the engine through a
simulator in `vim/tests.rs`. It handed every edit to the engine at once, typed a key handed
back to the editor at once, and converted line endings itself after each step. The app does
none of that:

- GPUI defers `cx.emit` until the outermost update ends, so the engine hears of its own
  edits (`InputEditsEvent`) after the run of keys, and the line-ending check's events after
  those.
- A key handed back (`Effect::Native`) is typed by the editor through `window.defer`, after
  the run.
- The line-ending check (ADR 1112) is an Undo of the edit and a replace with the converted
  text, both reported as edits.
- gpui-base's Undo replays the exact ranges of a step; text holding `\n` is its own step;
  an input method's commit is reported as one edit over the whole text.
- Edits the user didn't make in Vim (a format, a reload, a completion) land in the middle of
  an insert session.

Bugs that only show in that order (review findings 1, 2, 3 of the batch) passed every table.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A queue of edit events and handed-back keys, delivered after each run; the conversion as Undo + replace; exact-span undo; an outside-edit helper** | tests stay in-process (the 91 Vim tests run in under a second) | the tables find the app's order bugs; one helper for IDE edits | — | the simulator must follow the app when the app changes (`vim_text_to_editor` and `inserted_break_to_convert` are shared, not copied) |
| B. Run the tables through the GUI driver | seconds per case; 475 CRLF cases would take an hour | real order | — | flaky under load |
| C. Keep the simulator, add journeys for the found bugs | — | the order bugs stay unfound until a journey hits them | — | — |

## Decision
**A.** `deliver()` runs after every `run()` and after keys the editor types, and stops a
test with "the editor's events never settle" after 100,000 events. Undo and redo replay the
span the step's first edit had, as gpui-base does, so a loop that a diff would hide shows.
The fuzz test (ADR 1194) also types Backspace before the insert start then `.`, `o` then
`.`, `3o`, Replace-mode Enter and Backspace, and outside edits (a line above, an indent,
a shrink, a reload, the caret's line) between keys.

## Consequences
On main's engine and editor code the honest simulator failed: finding 1 (20 cases), finding 2
(16), finding 3 (14), finding 5 (12), finding 7 (6 and 10), the CRLF rerun (5 of 475: `3ob`,
`ob.`, a visual-block `c`), `k2::mapping_counts_noremap_and_held_keys` (`j¦xab` for
`a¦xjb`, ADR 1226), and three found by the new queue: an endless line-ending loop and an
undo that came back (ADR 1223), and marks sent to the file start by an input method's commit
(ADR 1229). Each is fixed in this batch.
