# 1136 — Arrow keys, Home and End in insert mode start a new undo step and a new `.` record

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-13 (im2) · **Related:** ADRs 0672, 1131

## Context
In insert mode the cursor keys went to the editor (ADR 0672). The whole session, arrows
included, stayed one undo step, and `.` replayed a record that spanned the move. So
`iab<Left>c<Esc>` then `u` removed `ab` and `c` together, and the `.` record mixed text from
both sides of the move.

`:help ins-special-special` says `<Left>`, `<Right>`, `<Up>`, `<Down>`, `<Home>` and `<End>`
in insert mode start a new undo sequence. Vim's redo of an insert after such a key is
the text typed after it, as an `i` at the cursor.

## Decision
Plain (unmodified) Left, Right, Up, Down, Home and End in insert and replace mode go
through the engine. The engine then:
1. ends the change so far: it becomes one undo step, and `.` gets its record if anything
   was typed;
2. moves the cursor;
3. starts a new session in place: a new change, a `.` of `i` (`R` in replace mode), and a
   count of 1. The session is not planned for macros (ADR 1131), so it replays as keys.

Shift, Ctrl and Alt arrows (selection, word moves) still go to the editor. While the
completion menu is open, the four arrows go to the editor too (ADR 1134).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The engine takes the plain cursor keys and splits the session** | One collapse per arrow while typing | `u` and `.` as in Vim | — | The editor's own Home (smart home) is replaced by Vim's `<Home>` (column 0) in insert mode |
| B. Keep arrows in the editor and watch for cursor jumps | — | Can't tell a typed arrow from a click or an IDE action | — | Guessing |
| C. Leave it (main) | — | One undo for the whole session | — | — |

## Tests
`crates/ide-ui/src/vim/tests/k2.rs::arrow_keys_in_insert_mode_break_undo`, native and engine
typing. Failed on main: after `iab<Left>c<Esc>`, one `u` gave `""` instead of `"ab"`.
`A12<End>3<Esc>j.` inserts `3` at the cursor (`3y`), as Vim's redo does;
`A12<Left><Esc>j.` repeats `12`.
