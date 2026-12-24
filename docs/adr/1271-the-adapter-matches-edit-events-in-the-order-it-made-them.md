# 1271 — The Vim adapter matches the editor's edit events in the order it made the edits

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Z, under spec §13.0 · **Tickets:** hardening Z (review of batch U, finding 2) · **Related:** ADRs 0672, 1220, 1222

## Context
While keys run the adapter makes three kinds of edits: the engine's own (`Effect::Edit`),
a collapse's undos and its edit (`Effect::Collapse`, one undo step per Vim change), and the
line-ending check's undo and edit (ADR 1222). GPUI hands their events over when the update
ends, in the order they were made. The engine follows its own as its own and passes over the
other two. Two counters held that: `skip_edits` was spent before `own_edits`, whatever the
order. `.` of `cw` is one run of own edits then a collapse: the first events (the engine's)
were passed over and the collapse's undos taken as the engine's own. Marks then followed the
collapse's undo of the first edit and its whole edit, not the change.

On main, `a b\n漢`, `ma` on 漢, `cwxy<Esc>w.` left mark `a` at byte 7, inside 漢 (right: 6),
and `` d`a `` panicked slicing inside the character
(`vim::tests::hz::marks_after_dot_of_cw_in_a_file_with_a_collapse`: 4 of 16 cases panicked;
`` `a `` itself hid it, because the jump snaps to the cluster's start). In the app that panic
is in the UI thread.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One queue of what is expected (Own, Skip), pushed as edits are made, popped as events come, as runs of one kind** | O(1) per edit and event; a collapse of thousands of undos is one entry | the simulator uses the same type, so it can't drift from the app | — | an event the adapter did not cause arriving between its own within one update would still take one's place (none known: the IDE's edits come in their own updates) |
| B. Match events by range (start, ends) | a compare per event | — | — | an undo's range is only known from the editor's history |
| C. Keep counters, spend own first | — | wrong for a collapse followed by more own edits | — | — |

## Decision
**A**: `vim::events::Expect` (`own`, `skip(n)`, `next`, `clear`) replaces both counters in
`editor/vim_keys.rs` and in the test simulator. Since a run's events all come when its update
ends, anything still expected when a key arrives or a run starts never came (an undo with
nothing left to undo) and is forgotten (logged at debug), so it can't swallow the next
typing.

## Consequences
- **Tests:** `vim::tests::hz::marks_after_dot_of_cw_in_a_file_with_a_collapse` (`` `a ``,
  `` d`a ``, a typed break, two `.`; native and engine typing; LF and CRLF) and
  `vim::events::tests`.
