# 0957 — TESTS hung the window once tests could run: the Debug button's tip locked the catalog `render_rows` already held

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** DBG-08, D-01, N-01, F-03a · **Related:** ADRs 0610–0613, 0951

## Context
The `learn-elixir` journey (ADR 0951) creates a Learn Elixir project, waits for the
toolchain, then runs Show Tests. The window froze: no frame, no input, the driver's
`key enter` unanswered for 90 s. A backtrace (lldb attached in the run container) showed
the UI thread in `futex_wait`:

```
iridis::exunit_ui::shared::lock          shared.rs:59
run_tip                                  nav.rs:834
{closure#13}                             nav.rs:528
render_rows                              nav.rs:520
```

The cause:
- `TestsNav::render_rows` locks the shared catalog once, for all the rows it builds
  (`let s = lock(&self.shared)`).
- DBG-08 added a Debug button to each runnable test row. Its tooltip text was built
  eagerly, in the same loop, by `run_tip`, which locks the catalog again.
- `std::sync::Mutex` is not re-entrant, so the thread waited on itself forever.
- While tests cannot run yet (`blocked`: toolchain or formatter still preparing), the tip
  says "Disabled: …" and takes no lock. So the hang starts on the first render of TESTS
  after tests become runnable, with any file, module or test row in view.

Since DBG-08 (2026-12-19), every project's TESTS view has hung once tests were ready. The
F-03a journeys never showed TESTS after that point, so they did not catch it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Build the tip from the catalog `render_rows` already holds (`command_tip(c, t)`); `run_tip` locks and calls the same function** | one lock per render, as before | one small function, a unit test | — | none |
| B. Build the Debug tip lazily in the tooltip closure, as the Run tip does | the same | — | — | the closure would capture the shared catalog for every row |
| C. A re-entrant lock (`parking_lot::ReentrantMutex`) | — | hides the next mistake of this kind | — | a new dependency for one call site |

## Decision
A (`exunit_ui/nav.rs`). This file is not one of DBG-09's (`ide-debug`, `debug_ui/`,
launch/attach/reload, run configurations), so the fix is made here.

## Consequences
- `learn-elixir` gets past Show Tests. The progress strip, Run All Tests and the exercise
  pass.
- Unit test `the_debug_tip_reads_the_catalog_already_locked`.
- Audit of `render_rows`: the only other `run_tip` call in it is in the Run button's
  tooltip closure, which runs later, after the lock is released.

## How to overrule
Revert to `run_tip(&self.shared, None, t)` in the Debug button. That brings the hang back.
