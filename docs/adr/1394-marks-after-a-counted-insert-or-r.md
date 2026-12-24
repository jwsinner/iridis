# 1394 — Marks follow the engine's own edits when they are made; `'.` after a counted insert is the last copy's start

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (review of batch AH, finding 5) · **Related:** ADRs 1323, 1354, 1355, 1358

## Context
After a counted insert or `R` (`3iab<Esc>`, `3Rab<Esc>`) the engine set `'.` and `'^` at
the end of the copies, and then the copies' own edit, reported by the editor after the run,
moved them again, past the copies. On main
(`vim::tests::hal::marks_after_a_counted_insert_or_r_are_where_vim_puts_them`, 80 failed
runs): the reviewer's `` 3Rab<Esc>0`. ``, `` 3iab<Esc>0`. `` and
`` 3iab<Esc>0`^ `` on `wxyzwxyzwx` (Vim: `ababa¦byzwx`, `abab¦abwxyzwxyzwx`,
`ababab¦wxyzwxyzwx`) landed elsewhere. Marks set with `ma` in a macro after a counted insert
moved the same way.

## Research
- `:help '.`, `:help '^`.
- Vim 9.1 (tmux, one key at a time; typed ahead, Vim puts `'.` elsewhere): after a counted
  insert `'.` is the start of the last copy (the start of its last line when the copy holds
  a line break, the line break itself when the copy ends with one); after a counted `R` it is
  the last character put in; `'^` is where the insert stopped. After `2iaé<Esc>` Vim's
  `'.` is on the `é` (byte offset 4 counted as a character offset); here it is on the last
  copy's `a`: a known difference.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Set the marks after the editor's report | — | the marks wait on the adapter's timing | — | a mark read in the same run is stale |
| **B. The engine's own edits move marks and jumps when they are emitted; their later report does not move them again (`own_followed`). After an engine undo or redo in the run (`history_pending`), whose report comes later, the edits after it follow at their reports as before** | the follow moved earlier, not added | one queue of flags, cleared at each `feed` | — | an edit's flag must pair with its report: the `Expect` queue's order |

## Decision
**B**, and `'.` after a counted insert (not `R`) at the last copy's start
(`last_copy_mark`).

## Consequences
- **Tests:** the test above (about 23 cases, engine and native typing, LF and CRLF, with
  macros setting `ma`); the existing `hab::a_macro_with_undo_in_it_keeps_marks_and_one_undo_step`
  still passes (it is what needed `history_pending`); the random-keys test types
  `` 3iab<Esc>`. `` and `` 3Rab<Esc>`^ ``.
- **Known difference:** `'.` after a counted insert of text with characters of more than
  one byte (`2iaé`). Listed in `docs/alpha/vim-mode.md`.
