# 1292 — Only undos that changed the text are expected, and what never comes goes when the update's events have come

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AB, under spec §13.0 · **Tickets:** hardening AB (review of batch Z, finding 3) · **Related:** ADRs 0672, 1222, 1271

## Context
A collapse (one undo step for a Vim change, ADR 0672) undoes up to its cap and, when it does
not reach the text before the change, redoes what it undid. It expected an event for every
undo it asked for, also those with nothing left to undo: gpui-base keeps 1,000 undo steps,
so an insert of more line breaks than that cannot be collapsed, and the last undos find
nothing. Those events never came. ADR 1271 forgets such entries when the next key arrives;
until then, an IDE edit landing right after the keys (a format on save's result, a reload,
a code action) was taken for one of them and passed over, so marks and an insert session did
not follow it.

On main, `vim::tests::hab::an_ide_edit_after_a_collapse_that_could_not_reach_the_start_moves_marks`
(mark `a` on `Z`, `A` and 1,001 line breaks, Esc, then an IDE edit adds a line at the top):
`` `a `` landed on the line break before `Z` in all 4 cases (native and engine typing, LF and
CRLF). The simulator's collapse had stopped at an empty history, which hid it; it now counts
as the app did.

## Research
- GPUI keeps one queue of effects (`App::pending_effects`) and runs it in order at the end of
  the outermost update: an entity's `cx.emit` and a `cx.defer` go to the same queue. A
  deferred call queued after the run's edits runs after their events have been handled.
- The line-ending check (ADR 1222) edits while those events are handled, so its own events
  come after such a call; what it expects must not be dropped by it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Count only the collapse's undos and redos that changed the text, and after the run (and after the line-ending check's edits) queue a deferred call that drops what was expected before it and has not come** | a rope compare per undo; one deferred call per run | an entry that never comes is gone before an IDE edit can arrive, whatever made it | — | an expected event that GPUI ever delivered after a later deferred call would be lost (none known: the adapter's edits and their events are synchronous) |
| B. Count precisely, keep forgetting at the next key | as A | any other wrong count still swallows an IDE edit until the next key | — | — |
| C. Clear the whole queue in a deferred call | as A | — | — | drops the line-ending check's entries, pushed while the run's events are handled: its undo and redo would be taken for IDE edits |

## Decision
**A.** `Expect` counts the events expected and those gone; `mark()` names the point reached,
and `forget_before(mark)` drops the entries expected before it that are still waiting (the
queue is in order, so they are at its front). `vim_keys::vim_forget_unsent_events` queues
the deferred call at the end of `vim_run` (at a slice's pause and a tab switch too) and in
`vim_line_endings_fixed`. `vim_collapse` stops at the first undo that changed nothing and
expects its undos and redos as counted. The forgetting at the next key (ADR 1271) stays as a
second net. The simulator queues the same call (`Queued::Sweep`) and collapses as the app
does.

## Consequences
- **Tests:** `vim::tests::hab::an_ide_edit_after_a_collapse_that_could_not_reach_the_start_moves_marks`
  and `vim::events::tests::only_what_was_expected_before_a_mark_is_forgotten`.
- A collapse with nothing to undo no longer passes up to its cap of no-op Undo actions to the
  views around the editor.
