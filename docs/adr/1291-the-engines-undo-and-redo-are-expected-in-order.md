# 1291 — The engine's undo and redo are in the queue of expected edit events

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AB, under spec §13.0 · **Tickets:** hardening AB (review of batch Z, finding 2) · **Related:** ADRs 1221, 1271

## Context
ADR 1271 matches the editor's edit events to one queue of what the adapter expects, in the
order it made the edits: the engine's own (`Own`) and a collapse's or the line-ending check's
(`Skip`). The engine's `u` and `<C-r>` (`Effect::Undo`, `Effect::Redo`) are dispatched to the
editor at once and make events too, but nothing was expected for them. In a run where they
come before the engine's own edits (a mapping, a macro, `.` after `u`), every event after
the undo was matched one place off: the undo took the `Own` of the engine's next edit, that
edit took a collapse's `Skip`, and the collapse's last edit was taken for an IDE edit. Marks
then moved twice for the same text, and a change in progress and a macro's undo group counted
the wrong edits.

On main, a mapping of `uAab<Esc>` after `x` left mark `a` one character right
(`xyab\nZ¦w`, by hand `xyab\n¦Zw`): `vim::tests::hab::undo_and_redo_in_one_run_leave_what_the_keys_typed_one_at_a_time_leave`
failed 30 of 44 cases (native and engine typing, LF and CRLF); a macro of `xu<C-r>A!<Esc>j`
left the mark on `w` (`a_macro_with_undo_in_it_keeps_marks_and_one_undo_step`, 4 of 28).

## Research
- gpui-base replays one undo step per `Undo` and makes one event for it; with nothing to
  replay it makes none and passes the action on to the views around the editor
  (`replay_history`: `cx.propagate()`).
- gpui-base keeps no undo step for a change that changes nothing (`record_transaction` drops
  one with equal old and new text; `is_noop_batch` drops a chain that comes back to where it
  began), so an undo that leaves the text as it was had no step to undo, and neither will a
  further one.
- ropey's `==` compares lengths, then chunks up to the first difference; a `Rope` clone is a
  reference count.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A third kind, `History`, expected for each undo or redo that changed the text, matched as an edit the engine did not make; the count stops at the first that changed nothing** | a rope clone and one compare per undo, which stops at the first difference; `10000u` with a short history dispatches one undo too many, not 9,990 | events line up in any order of `u`, `<C-r>` and the engine's edits; the simulator uses the same queue | — | a step whose undo leaves the same text (none gpui-base keeps) would end a counted `u` early |
| B. Expect undos as `Own` | as A | an undo would not reach a change in progress or an insert session, which must see it as an edit they did not make (ADR 1221) | — | the insert session's span would miss the undo |
| C. Match `Own` events by their range | a compare per event | an undo's range is known only from the editor's history (ADR 1271, B) | — | — |

## Decision
**A**, in `vim::events` (`Expected::History`, `Expect::history`) and `vim_keys::vim_apply`.
`vim_observed` treats `History` as it treats an edit nobody announced (`ours = false`):
marks follow it, a change and a macro's group count it, an insert session sees it. The Vim
simulator does the same.

## Consequences
- **Tests:** `vim::tests::hab::undo_and_redo_in_one_run_leave_what_the_keys_typed_one_at_a_time_leave`
  (11 cases: `u`, `3u`, `<C-r>`, `uu`, `<C-o>u` in insert mode, each as one mapping against
  the same keys typed one at a time, then `` `a ``; native and engine typing, LF and CRLF) and
  `a_macro_with_undo_in_it_keeps_marks_and_one_undo_step` (7 macros with `u` or `<C-r>`, `3@a`
  too: mark, one undo step for the run). The random-keys test types macros with `u`, `<C-r>`
  and `<C-o>u` and counted `u`.
- The simulator no longer keeps an undo step for an edit that changes nothing, as gpui-base.
- Found, not fixed (out of this finding): `.` after `Ac<C-o>ud<Esc>` replaces the next line's
  text (`w` becomes `d` and a line break) also when typed one key at a time. After `<C-o>u`
  the insert restarts at the engine's caret from before the undo, and the undo's event, which
  comes after, is taken for typing. Listed in the batch's progress entry and the known
  limitations.
