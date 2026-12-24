# 1273 — During a sliced run a click stops it, typed text waits for it, and IDE edits land

**Status:** accepted. Amended 2026-12-24 by hardening AB (ADR 1290): a click anywhere in the window stops the run; a caret move that is not a click no longer stops it (the run goes on from where the caret is, as after an IDE edit).
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Z, under spec §13.0 · **Tickets:** hardening Z (review of batch U, finding 4) · **Related:** ADRs 1195, 1221, 1228

## Context
ADR 1228 runs a long macro in slices so the window paints and Esc gets in. Between slices the
window takes all input, and nothing said what it does to the run:

- **A click** moved the caret; the next slice adopted it, so the rest of the run edited at the
  clicked place. On main, `20000@b` of `A!<Esc>` on line 6 with a click on line 16 left line
  16 ending in hundreds of `!` (journey `vim-mode`: "the macro went on at the clicked line
  16").
- **An input method's commit** in insert mode mid-macro went to the editor's own handler
  (Vim's text route follows the mode; ADR 1133), into the buffer ahead of the macro's
  remaining text.
- **A typed key** already waits behind the macro's keys in the engine's queue.
- **An IDE edit** (a format on save, a reload, a code action) lands as between keystrokes.

## Research
- Vim reads keys typed during a macro from the typeahead buffer after the macro's keys;
  `<LeftMouse>` is such a key, so a click waits too. Ctrl-C interrupts (`:help CTRL-C`).
- Here the window is live during the run, so a click is seen at once: waiting it out would
  show the caret where the user clicked while the macro still edits elsewhere, then move it
  there seconds later.
- GPUI stops an event when an action runs in its handler (actions stop propagation by
  default), so anything the adapter dispatches in a mouse listener (Undo, Redo) must let the
  event go on.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A click stops the run as Esc does, where the run was, before the editor moves the caret; any other caret move between slices stops it at its next slice; typed text and commits queue after the run; IDE edits land and the run goes on against the new text** | one flag test per mouse-down and per caret notification; the slice loop is unchanged | the mouse is a second way to stop a runaway macro; nothing edits where the macro never pointed | the caret goes where the user clicked | a jump made from a panel during a pause (rare) stops the run there, so an insert's count copies land at the new caret |
| B. Queue the click after the run (Vim's order) | — | the click's place must follow the run's edits | the caret jumps back, then later to the click | a drag selection during the run has no place to wait |
| C. Pin the caret: undo the click's move until the run ends | — | — | clicks seem ignored for seconds | — |
| D. Hold IDE edits until the run ends | — | format on save and reloads would need a queue in batch X's and Y's code | — | out of this batch's area |

## Decision
**A**, in `editor/vim_keys.rs`:

- `vim_pointer_down` (called first from the editor area's capture mouse-down listener in
  `split.rs`): while a run is sliced and replay keys wait, `interrupt` and run now, then
  `cx.propagate()` so the click still reaches the editor.
- At a pause the adapter keeps the caret the run left (`paused_caret`), moved with every edit
  it did not make (a format, a reload) as a mark moves. A caret notification with the caret
  anywhere else interrupts the run, which ends at its next slice.
- While a run is sliced, platform text goes to the engine as keys (`TextRoute::Keys`, the
  input overlay registered in insert mode too), queued after the run.
- Scrolling is not a click and does not move the caret: the run goes on.

## Consequences
- **Test:** the `vim-mode` journey's click step (`macro_click`): `20000@b` of `A!`, a click
  on line 16; the clicked line must stay as it was and the run must stop. Fails on main (the
  clicked line ended in `!`), passes here; without `cx.propagate()` the click never moved the
  caret, which the step also catches.
- **Perf:** ADR 1228's numbers hold. Paired runs of the `vim-mode` journey, debug driver
  builds of main 148ed63 and this branch (`--exe`, the same build folder), llvmpipe under
  Xvfb in `iridis-linux-run:spike`, alternating, three pairs, 1-minute load 7.3–12.8 (other
  agents building). The driver polls at about 96 ms, so times below that read as one poll.

  | | main 148ed63 | branch |
  |---|---|---|
  | `500@a` of `jk` (1,000 steps): a key typed during it answered | 95.8–96.1 ms | 96.2 ms |
  | `500@a`: the `x` typed after it landed | 289–492 ms | 289–489 ms |
  | `50000@a` of `jk` (100,000 steps): a key typed during it answered | 88–93 ms | 74–93 ms |
  | `50000@a`: the `x` typed after it landed (time to finish) | 0.85–1.29 s | 0.85–1.06 s |
  | `20000@b` of `A!`, then Esc: Esc answered | 168–218 ms | 174–199 ms |
  | `20000@b` of `A!`, then a click on line 16 | the clicked line got `!` (3 of 3) | unchanged (3 of 3) |

  The slice loop has no new work; a caret notification during a pause costs one comparison.
- Known limitation: an IDE edit between slices is not held; the run goes on against the text
  as the edit left it (marks and an insert session follow it, ADR 1221).
