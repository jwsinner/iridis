# 0940 — The TESTS view froze the app: the Debug button's tooltip is built lazily

**Status:** superseded by ADR 0957. Lead note (2026-12-23, batch A merge): batches A and B both found and fixed the TESTS freeze. B's fix (ADR 0957) was kept because it has a regression test, and A's `debug_tip` change was dropped in the merge. The diagnosis here stands.
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A (found while re-shooting O-02's screenshots), DBG-08 · **Related:** ADR 0270 (test results in the GUI and their shared state)

## Context
While re-shooting O-02's FunctionClauseError screenshot, opening the TESTS view froze the
whole app. It happened from the activity bar and from **Show Tests** alike, in the library
fixture, trusted. The main thread waited on a futex forever and used no CPU, and the window
stopped drawing.

The cause is a lock taken twice on the UI thread. `TestNav::render_rows` holds the shared
test-state mutex (`lock(&self.shared)`, ADR 0270) while it builds the visible rows. DBG-08
added a Debug button to each row. For a trusted project, that button built its tooltip text
right away with `run_tip(&self.shared, …)`, and `run_tip` locks the same mutex. A
`std::sync::Mutex` is not re-entrant, so the second lock never returns. Every file and
test row has a debuggable target, so any trusted project with a test file froze as soon as
the TESTS view showed a row. An untrusted project did not freeze, because its tooltip is
"Disabled: …" and takes no lock. That is probably why DBG-08's own checks missed it. Main
(ebc21fd) has the bug.

## Decision
- The Debug tooltip is built **when it opens**, like the Run button's tooltip next to it:
  the closure keeps a clone of the `Arc` and the blocked reason, and a small `debug_tip`
  function builds the text. No lock is taken while `render_rows` holds one.
- This also removes a string format per visible row per frame. The tooltip text was built
  for every row even though it is shown for one row at a time.
- Checked in the app: the TESTS view opens, runs and selects tests (O-02's screenshots
  were shot with it).

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Lazy tooltip (chosen)** | less work per frame (no format per row) | same pattern as the Run button; 15 lines | same text |
| Pass the held guard's `Catalog` to `run_tip` | same as before (a format per row) | changes `run_tip`'s signature, used by the header too | same |
| A re-entrant lock (`parking_lot::ReentrantMutex`) | a little slower per lock; `RefCell` inside for mutation | hides the next nested lock instead of fixing it | n/a |
| A debug-build "already held on this thread" check in `lock` | none in release | needs a guard wrapper type, and `debug_ui` (DBG-09's area) also calls `lock` | n/a; left for later |

## Consequences
- The rule from ADR 0270, "neither side holds the lock across a call that may lock it", is
  now kept in `render_rows`. Other `run_tip` callers take no lock first (the header and
  the Run tooltip).
- There is no automated UI test for it: ide-ui has no harness that renders a view in
  tests. A render test for TESTS rows is listed as not done (ADR 0941).
