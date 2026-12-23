# 0984 — Breakpoints follow line edits; the engine is re-armed at the new line when the file is saved

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** hardening batch C agent, under spec §13.0 · **Tickets:** DBG-09 (hardening) · **Related:** ADRs 0532, 0914, 0915

## Context
DBG-09's "Not landed": "Breakpoints don't follow line edits; an edit that moves lines keeps
the breakpoint on its old line number". If you add two lines above a breakpoint on line 7,
the dot stays on line 7, which now holds other code. After the save and the reload, it
stops there. This affects the gutter, the session model and the engine.

## Research
- **What other tools do.**
  - VS Code moves the decoration with the text at once. Its debug adapter is sent the moved
    breakpoints only when the file is saved: until then the running program has the old
    lines.
  - IntelliJ's line breakpoints sit on a document range marker and move with it.
  - Both keep a breakpoint whose line was deleted on the line that takes its place.
- **What the VM has.** The engine resolves a breakpoint against the module's loaded code,
  which is the saved file's (ADRs 0914, 0915). An unsaved edit changes nothing there. Until
  the save, the old line number is the one that is right for the VM.
- **What the editor reports.** Every edit of a tab reaches `Editors::on_edits` as an
  `InputEdit` (start, old end and new end, in rows and byte columns), after the text has
  changed. The `diags`, `git` and `blame` marks already follow edits this way. Typing, the
  hot path (`edit.input`), is an edit that stays on one row.
- **When the row an edit starts on moves.** Enter typed in front of a line's code
  (column 0, or inside its indentation) pushes that line down. Enter at the end of the line
  or inside it does not. Deleting lines joins them into the row the deletion starts on.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Move at once in the gutter and the model; re-arm in the engine on save; revert puts them back** | One comparison per typed key; the rest only for edits that add or remove lines in a file with breakpoints | The dot stays on its code; the VM is armed where its code has the line | The tooltip says it moved, and where it is armed until the save | — |
| B. Re-arm in the engine on every edit | A request per line-changing edit | The VM is armed at a line its code does not have yet: it stops at the wrong code until the reload | — | Breakpoint state flickers while typing |
| C. Move only on save (diff the saved text) | A diff per save | The dot sits on the wrong line while editing | Jumps on save | Diff guesses on rewritten blocks |
| D. Leave it | — | The DBG-09 limitation stays | — | — |

## Decision
- **A**.
  - `ide_debug::lines` (pure): `LineEdit { start, before_code, old_end, new_end }` and
    `shift`/`shift_line`.
    - Rows above the edit stay where they are.
    - Rows below it move by the rows it added or removed.
    - At its first row, the row is pushed down only by a pure insertion in front of its
      code.
    - A row inside replaced text keeps its offset while the new text is that long. A
      formatter's rewrite of a block therefore keeps its breakpoints. Otherwise the row
      lands on the last new row.
  - `Breakpoint` gains `armed`, the line the engine holds. `line` is the editor's.
    - `Command::ShiftLines` moves `line`. Two breakpoints that land on one line become
      one, and the dropped one is cleared in the engine. Nothing else is sent.
    - `Command::FileSaved` clears every moved breakpoint at `armed` and sets it at
      `line` (BREAKPOINT_CLEAR/SET, or the `_PENDING` pair in a test run). `armed` is
      then `line`.
    - `Command::FileReverted` puts `line` back to `armed`. It is sent on reload from disk,
      revert, or closing a dirty tab.
    - Everything that addresses the engine (clear, options, a new set, resolved and stop
      events) uses `armed`.
  - **Editor** (`editor/debug_marks.rs`, `Editors::debug_follow_edits`, called from
    `on_edits` after the blame marks). If every edit stays on one row, it returns after
    that one check. A tab without breakpoint marks returns after a second check. Otherwise
    the gutter's breakpoint and "moved here" marks shift at once, and
    `EditorsEvent::BreakpointLines` takes the edits to the session.
  - **Gutter:** "verified" compares the resolved line with `armed`. The tooltip of a moved
    breakpoint adds "Moved with your edit from line N: armed here when you save".
- **Tests:**
  - `ide-debug` `lines::tests` (3);
  - `session::breakpoints_follow_line_edits_and_are_rearmed_on_save` covers a move, the
    save's CLEAR and SET at the new line, a revert, and two breakpoints merged by a
    deletion;
  - `ide-ui` `editor::debug_marks::tests` covers `before_code` for Enter at column 0,
    inside the indent and at the end of the line, and a typed character.

## Measurement
`edit.input` was measured with paired runs of main (3b06d98) and the branch: release
builds of `iridis`, the in-app driver (`IRIDIS_PERF_EDIT`, 10k-line file, 200 keystrokes,
ADR 0153), llvmpipe under Xvfb in `iridis-linux-run:spike`. There were 32 rounds in four
sets, at a 1-minute load of 1.3–32. The order alternated within each set (A B, B A).

| Metric | main median | branch median | paired difference, median [IQR] |
|---|---:|---:|---:|
| work p95, frames (the budget's unit) | 0.34 | 0.40 | +0.01 [−0.01, +0.14] |
| work p95, ms | 5.56 | 6.63 | +0.17 [−0.14, +2.28] |
| painted p95, frames | 0.77 | 0.77 | +0.01 [−0.07, +0.05] |
| handled p95, ms | 1.41 | 1.71 | +0.05 [−0.05, +0.55] |

- Every run typed the same text (one text hash), with 0 lost frames.
- **The host has two speeds.** A run's typing is either fast (work p95 about 2.5–3.5 ms)
  or slow (about 6–7 ms), with handled time and draw time both scaling by about 2x. Both
  binaries show both speeds, and they change from one minute to the next for both. In the
  same speed, the pairs are equal: 11 such pairs in the first two sets differ by −0.06 ms
  at the median.
- Main was fast in 12 of 32 runs and the branch in 5, which is what moves the medians by
  binary.
- **Control.** A third binary is the branch without the `debug_follow_edits` call, the
  only change on the typing path. In the last set (8 rounds rotated three ways, load
  7–32), main, the branch and the control were fast in 1, 1 and 3 of 8 runs. The paired
  medians were branch − main +0.36 ms and control − main −0.15 ms.
- Removing the call does not make the branch slow more often, so the fast and slow
  speeds come from the host, not from the code: a laptop CPU (i7-11850H, 2.5–4.8 GHz)
  shared with other agents' builds.
- In the budget's unit the paired difference is +0.01 frames against a threshold of
  1.0. `edit.input` does not move. No budget change.
- On a quiet host, the founder's machines would show the single speed. The paired check
  can be repeated there with the same driver.

## Consequences
- Between a save and the reload that loads its code, the engine is armed at the new line
  in the old code. A Phoenix reload happens before the request runs, so the request stops
  at the right line. A compile in another OS process is already best-effort for its first
  request (ADR 0915). For that request, the breakpoint resolves against the old code's line
  of the same number.
- A change made outside Iridis (another editor, a git checkout) moves nothing, whether
  the file is open or not. Its breakpoints keep their numbers, as before. A reload from
  disk puts moved breakpoints back on the lines the engine holds.

## How to overrule
For B, send `FileSaved` from `Command::ShiftLines` (one line in `model.rs`). To turn
following off, return at the top of `debug_follow_edits`.
