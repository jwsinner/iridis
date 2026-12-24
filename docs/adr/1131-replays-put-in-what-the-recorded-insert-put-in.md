# 1131 — Macros and `.` put in what the editor's insert put in (auto-pairs, completion, indentation); the register keeps the typed keys

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-07, VIM-08, VIM-18 (im2) · **Related:** ADRs 0670, 0672, 0684

## Context
In Iridis, insert mode types through the editor (ADR 0672): auto-pairs, auto-indent and the
completion menu act on what is typed. A replay is typed by the engine, which has none of
them. So a macro recorded as `A(foo<Esc>j` put in `(foo)` while recording and `(foo` on
replay; `A En<Tab>` accepted `Enum.map` while recording and typed a tab on replay. Also, a
key held for an insert-mode mapping (`imap jk <Esc>`, then `jx`) was recorded twice
(`Ajxjx<Esc>j`). A count with an auto-pair (`2A(`) put the copy between the pair:
`a(())`.

What does Vim do? `:help q` records the typed keys and `:help @` executes them as typed. In
Vim those keys go through the same insert mode again, with its completion and indenting.
The user sees the same result as the recording, because the same machinery runs twice.
`:help .` repeats the last change; for an insert, that is the inserted text
(`:help quote.`), not the keys.

## Decision
Per case, the goal is what Vim's user sees: a replay gives what the recording gave.
1. **The register keeps the keys as typed** (`A<Space>En<Tab><Esc>j`), so `:reg`, `"ap` and
   editing a macro as text work as in Vim (in Vim notation, ADR 0678).
2. **While recording, each insert session is planned.** The engine stores its key range in the
   recording and its `InsertRecord` (the text the session left, ADR 0672) per register.
3. **A replay of an unchanged register puts in the record.** Each planned key range is
   replaced by one internal key that applies the record. A register written since (a yank,
   `:let`, an uppercase append) has no plan and replays as keys.
4. **Sessions that cannot be planned are replayed as keys:** an insert with `<C-o>`, or split
   by an arrow key (ADR 1136).
5. **`.` keeps the inserted text** (it already did: `dot_puts_in_what_the_insert_put_in`
   passed on main), and `.` after a replay repeats the replayed insert.
6. **A key a mapping held and gave up is recorded once**, when it is finally run.
7. **A count repeats the whole text the session put in**, after an auto-paired closer.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Plan inserts while recording, apply records on replay** | One record per session, stored with the register | Replays match the recording | — | A replay in another context (other indentation) puts in the recorded text, not a re-indented one |
| B. Replay keys through the editor's insert machinery | Each key re-enters the UI loop | Auto-pairs and completion run again; completion is asynchronous, so a replay would race the menu | — | Non-deterministic replays |
| C. Turn auto-pairs and completion off while recording | — | The recording differs from normal typing | Surprising | Users record with the helpers they rely on |
| D. Leave it (main) | — | `(foo` instead of `(foo)` on replay | — | — |

## Tests
`crates/ide-ui/src/vim/tests/k2.rs` (the simulator now has auto-pairs and a Tab completion):
- `a_macro_puts_in_what_its_recording_put_in`: failed on main, the replay gave `"x(foo)\ny(foo"`.
- `keys_held_for_a_mapping_are_recorded_once`: failed on main, the register held `Ajxjx<Esc>j`.
- `a_count_repeats_what_auto_pairs_put_in`: failed before the fix, `2A(` gave `a(())`.
- `dot_puts_in_what_the_insert_put_in`: passed on main (Covered).
- `counted_edits` (VIM-18): passed on main (Covered): `3ifoo`, `3o`, `5.`, a clamped
  `999999999dd`, `3x.`.
