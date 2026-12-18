# 0401 — Warm on open is visible: status item, muted RUN dock rows, hand-over text

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-08 GUI, under spec §13.0 · **Tickets:** C-08 (checklist items 4–5)

## Context
Background work the user did not start must say what it is doing, must never block, and
must visibly make way for the user's own Run or test (ADR 0310: the warm job is stopped and
requeued, or promoted to normal priority when stopping it would waste more than it saves).

## Decision
1. **Status bar item** (`status-warm`, left of the path): "Warm-up queued (…)", "Warm-up
   waiting for Mix (…)", "Warming up: fetching dependencies (…)…", "Warming up: compiling
   (dev)…", "Warm-up paused for your build (compiling (dev) next)", "Warming up: … at
   normal priority for your build", "Warm-up cancelled" and "Warmed up (dev) in 22.7 s".
   The success text disappears after 20 s. A failure stays as a warning ("Warm-up failed:
   `mix compile` exited 1 — show output") until the next open. Clicking the item opens the RUN dock at the warm job. The item is never a
   dialog.
2. **RUN dock rows.** Each warm job is an ordinary job row, titled "Warm-up: compile (dev)"
   or "Warm-up: fetch dependencies (<reason>)", with muted text. A note explains it:
   "Warm-up (opt-in): low priority; your own builds and tests go first. Cancel stops the
   whole warm-up." Its button reads **Cancel
   warm-up** and cancels the whole `WarmRun`. Adding a warm row never takes the dock's
   selection.
3. **Hand-over text** (ADR 0310):
   - A running warm job reads "Running at low priority".
   - A user job queued behind it reads "Queued (next) · the warm-up finishes or makes way
     for it".
   - On `Yielded{requeued: true}` the warm row reads "Paused for your build · Queued …".
     On `requeued: false` it reads "Running · continues at normal priority for
     your build".
   - Finished warm rows say "made way for your build (N×)" or "(raised to normal
     priority)", and the record line adds "made way for a user job N×" or "raised to
     normal priority for a user job".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Status item + dock rows from the queue (chosen)** | Reads state already kept by the queue | Same rows, output and Cancel as every job | Quiet, one place to look |
| B. A dedicated warm-up panel | Another view to keep in sync | Duplicates the dock | Heavier for a background task |
| C. Toast notifications | — | Easy to miss the yield | Noisy at every open |
| D. Hide warm jobs from the dock | — | The user cannot see why `_build` is locked | Mysterious waits |

## Consequences
- The user sees why their run waits (at most the hand-over, ADR 0310), and that the
  warm-up gave way.

## How to overrule
`status_text` in `crates/ide-ui/src/workspace_warm.rs`; `mix_state_text` in
`crates/ide-ui/src/exunit_ui/dock.rs`.
