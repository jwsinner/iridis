# 1420 — The adapter counts the undo steps the editor records; a collapse undoes the change's own steps and no more (amends 1130, 1391)

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AO, under spec §13.0 · **Tickets:** hardening AO (review of batch AL, findings 3 and 4) · **Related:** ADRs 0433, 0672, 1130, 1271, 1291, 1292, 1356, 1391 (amended)

## Context
gpui-base's undo manager has no public undo depth, no call to drop a redo step and no empty
step (ADRs 1356, 1391). So the adapter makes a Vim change one undo step by undoing the
editor until the text is the text before the change, then putting the result back as one
edit (the collapse). Since ADR 1391 the engine counted how many times a change came back to
its starting text (`ChangeTrack::check`, `passes`) and the collapse undid until it had met
that text as often. That inference from texts failed again:

- **Finding 3.** gpui-base joins a run of Backspaces into one undo step
  (`EditIntent::Backspace`, `is_adjacent`). A run that passed the change's start counted a
  return the editor's history never has, so the collapse undid past the change's start into
  the user's earlier changes, and when one of those had also come back to the same text it
  stopped there and folded the steps between into the change. On main
  (`vim::tests::hao::u_after_a_change_with_joined_backspaces_keeps_the_changes_before_it`,
  20 of 32 runs): on `x`, `AQ<Esc>x`, `Aa<BS><BS>y<Esc>`, `uu` gave `x` with native typing
  (Vim 9.1: `xQ`), and `u<C-r>` after `Aa<BS><BS>x<Esc>` brought back the old `xQ`.
- **Finding 4.** A macro run's collapse (ADR 1130) had `passes: 1`: it stopped at the first
  time it met the run's starting text. On main
  (`a_macro_run_that_comes_back_to_its_start_is_one_undo_step`, 16 of 24 runs): with `@a` =
  `xPx`, `$x0@a` on `abcz` then `uu` gave `bc` (Vim: `abcz`): the run took three `u`.

## Research
- gpui-base 1.0's undo manager (`src/input/base/undo_manager.rs`, MIT/Apache; read as a
  dependency): `push_batch` joins an edit to the newest step when no boundary was set since,
  the intents match and are not `Atomic`, the batch sizes match and `is_adjacent` holds —
  typing (no line break) that continues where the step's text ends, or replaces the one
  character before the caret (`rewrites_typed_char`); a deletion that ends where the last
  began (Backspace) or begins where it began (Delete) — and the step holds fewer than 1,000
  keystrokes. `replace` and `insert` (the adapter's edits, a collapse's) are `Atomic`: a step
  of their own, and a boundary. Undo and redo set a boundary; so do an edit that changes
  nothing (no step), the editor's mouse-down, Escape, blur and the shift-select actions,
  which send no edit event. An input method's composition is one `Atomic` step reported as
  one edit over the whole text.
- The public API: no depth, no transaction bracket, no history observer
  (`begin_transaction` is `pub(super)`); `unselect` breaks joining but also collapses the
  selection. `InputEditsEvent` reports every recorded edit, in order.
- `:help undo-blocks`: one change, and one register run, is one undo step. Vim 9.1 (tmux,
  one key at a time) for every case of the tests below and the new oracle `VIM_UNDO`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep inferring from texts (ADR 1391), add the Backspace rule to the engine | per key, a compare of the span the change covered | the engine must model which events joined, from offsets it sees late | — | each round has missed a case: the walk can still undo past the change |
| **B. The adapter counts the steps the editor records (`vim::events::Steps`): its own edits, undos, redos and collapses when it makes them (it knows whether each changed the text), the line-ending check's as a net-zero boundary, the other edits by their events with gpui-base's joining rule; the engine marks a change's and a macro run's start (`Effect::Begin`); the collapse undoes that many steps, then on through edits counted as joined (each may have been a step of its own) until the text is the text before** | the collapse makes exactly its own undos (the old walk could undo to the cap, then redo); no per-key compare in the engine any more | one model in `events.rs`, shared by the adapter and the simulator; the simulator's own undo stack (with gpui-base's joining) checks it | — | a boundary the adapter cannot see (a click in insert mode) makes it count low: the walk then goes on through the edits counted as joined, never past them; Edit → Undo from the menu during an insert is counted as typing (high): the walk then does not find the text before and leaves the steps |
| C. Break joining at every edit (`unselect`) so each edit is a step | one step per keystroke: a 1,000-key insert fills the editor's history and the collapse cannot reach its start | simple | the selection is collapsed under the user | loses the typing a long insert holds |
| D. An upstream transaction or depth API in gpui-base | best | exact | — | not available; no fork (ADR 0433); the request is recorded below |

## Decision
**B.** The count is never high where the adapter knows: every edit the rule cannot be sure
joined is counted as joined, and the collapse treats those as maybe-steps. So it undoes the
change's own steps and no more, and a change that came back to its start on the way (ADR
1391's case) is undone to its start. When the start is unknown (no `Begin`, a count below it)
or the text before is not reached, the steps are left as they are, as before. ADR 1391's
`passes`, `ChangeTrack::check` and the span compare go. A macro run's chunked collapse (ADR
1130) keeps the run's start, so each chunk folds back into the one step.

Upstream request (not filed): gpui-base `EditorState` could expose its undo depth, or a
public `begin_transaction`/`commit_transaction` bracket, or a "history changed" event; any
of them makes the count exact without a model of its joining rule.

## Consequences
- **Tests:** the two tests above (native and engine typing, LF and CRLF; the undos each
  collapse made: three with native typing, four with the engine's), the oracle
  `undo_after_changes_that_pass_their_start_matches_vim` (21 Vim results × 4), the model's
  unit tests in `vim::events` (gpui-base's joining case by case, the 1,000-keystroke split,
  the walk), and a new invariant in the random-keys test: after every key the count is never
  above the simulated editor's undo stack, and below it by at most the edits counted as
  joined. The random-keys test also types `Aa<BS><BS>y<Esc>u`, `ab<BS><BS><BS>c<Esc>`,
  `qaxPxq`. ADR 1391's and 1356's tests still pass.
- The simulator no longer records an undo step for an IDE edit that changes nothing, as
  gpui-base does not (found by the new invariant).
- **Known differences kept:** ADR 1356's (after a change that ends where it began, `u` takes
  back the change before it; `<C-r>` right after it can redo its first step).
