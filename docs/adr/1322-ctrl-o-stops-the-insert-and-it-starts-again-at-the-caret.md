# 1322 — `<C-o>` stops the insert as an arrow key does, and the insert starts again where the command left the caret

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AE, under spec §13.0 · **Tickets:** hardening AE (review of batch AB, finding 3; ADR 1291's "found, not fixed") · **Related:** ADRs 1131, 1136, 1221, 1291

## Context
After `<C-o>`'s command the insert started again at the engine's caret at the moment the
command ended. An undo (`<C-o>u`) is dispatched to the editor and moves the caret only when
the editor runs it, so the new start was where the caret had been before the undo; the
undo's edit event, which comes later, was then taken as typing or applied a second time to
the session's starting text. The record `.` repeats spanned text the insert never touched,
and `.` kept the command the insert began with (`A`, `cw`, `o`), so it deleted. `<C-o>` did
not end the change either: `<C-o>u` after engine typing undid one character.

On main (`vim::tests::hae::dot_after_an_insert_with_ctrl_o_repeats_only_what_was_typed_after_it`,
32 of 40 runs):

- `Ac<C-o>ud<Esc>j.` on `xy`/`wv`/`Zw` gave `wd` and a line break for `wv` (Vim: `wdv`),
  typed one key at a time too;
- `RX<C-o>uY<Esc>j.` on `xy`/`wv` gave `YxyY¦xwv`: the line break was gone;
- `Ac<C-o>u<Esc>j.` did nothing (Vim repeats `Ac`).
- `iabc<C-o>u<Esc>` with engine typing gave `abxy` (Vim: `xy`).

The property test `dot_after_ctrl_o_never_deletes_text_the_insert_did_not_touch` (9 commands
× 6 inserts with `<C-o>u`, `<C-o><C-r>`, `<C-o>x`, `<C-o>h` × 3 endings × native and engine
typing × LF and CRLF) failed 242 of 648 runs (`ic<C-o>ud<Esc>` then `.` two lines down
joined the empty line above).

## Research
- `:help ins-special-special` lists `CTRL-O` with the arrow keys: "They stop the current
  insert, do something, and then restart insertion. … The changes … before and after these
  keys can be undone separately. Only the last change can be redone and always behaves like
  an "i" command."
- Vim 9.1 (`vim -u NONE`): `Ac<C-o>ud<Esc>j.` → `wdv`; `ia<C-o>xb<Esc>u` takes back only
  `b`; `cwq<C-o>lr<Esc>j0.` puts in `r`; `Ac<C-o>u<Esc>j.` repeats `Ac`; `ia<C-o>x<Esc>j0.`
  repeats `x`; `RX<C-o>uY<Esc>j.` puts `Y` in before the cursor.
- The adapter runs the engine's Undo and Redo at once (`FocusHandle::dispatch_action`, ADR
  1291), so the text and caret the next key sees have them; their events are delivered when
  the update ends, after the keys of the same run. The adapter's caret observer leaves
  insert mode alone, and `vim_settle` syncs the caret only when it is inside a cluster, so in
  the app the engine sees the undo's caret at the next key; the simulator syncs at every
  run's end.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `<C-o>` ends the change as an arrow key does (`.` gets what was typed, one undo step); its return marks the session `restart`; at the next key or caret sync the insert starts at the caret as it is then (a new change, the starting text taken after); the engine's undo and redo events are not taken by an insert session or a change; `.` after the restart is `i` (`R` in Replace mode)** | none per key; a flag test | one rule for every command `<C-o>` runs, whatever the order its events come in | — | in Replace mode `.` replaces as an arrow key's does (ADR 1136), where Vim's puts the text in |
| B. Wait for the undo's event before starting again | — | the next key of the same run comes before the event; it would wait for the update's end | — | keys queued behind an event that may not come (nothing to undo) |
| C. `.` after an insert with `<C-o>` repeats nothing | none | — | — | loses what Vim repeats |

## Decision
**A.** In `vim/insert.rs`, `<C-o>` calls `Vim::split_insert` (what an arrow key did first:
the record for `.` and `seal_change`); `Vim::resume_insert` returns to insert or Replace mode
and marks `InsertSession::restart`, with the stacks cleared (ADR 1320) and `.` set to `i`
or `R`. `Vim::adopt` starts the insert at the caret when it runs next (the next key's step,
or a sync) and begins its change against the text then; `Vim::step` takes the starting text
after that, and `passthrough` sends the next key through the engine while `restart` is set.
`Vim::observed_edit` takes what the adapter expected of the event (`Option<Expected>`):
the engine's undo or redo moves marks and counts in a macro's undo group as before (ADR
1291), but no longer counts in a change or reaches an insert session, which already hold it.

## Consequences
- **Tests:** the two above (the expected texts are Vim 9.1's; for `R`, `.` replaces, as
  documented in the test), and the random-keys test types `Ac<C-o>ud<Esc>j.`,
  `RX<C-o>uY<Esc>j.`, `qaiz<C-o>xy<Esc>q` and `◀<C-o>u` among its keys.
- `<C-o>` makes the typing before it, the command and the typing after it three undo steps,
  as in Vim; the known limitation "`<C-o>` in insert mode splits that insert into two undo
  steps" is withdrawn (it is Vim's behaviour), and so is ADR 1291's "`.` after
  `Ac<C-o>ud<Esc>`".
- Known difference, not changed: from the end of a line `<C-o>` keeps the caret past the
  last character (Vim puts it on the last one and back after a command that does not move
  it), so `Ac<C-o>hd` puts `d` before `c`, where Vim puts it before `y`.
