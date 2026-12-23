# 0941 — Not landed in hardening batch A, and what is left for the lead

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A · **Related:** ADRs 0711, 0930–0940

## For the lead (protected files; exact text in the ADRs)
- `perf/e2e.toml`: the `framework-phoenix` scenario (ADR 0930), and the
  `graph-otp-lab-10k` and `log-flood-50k` scenarios (ADR 0931).
- `perf/budgets.toml`: the `framework.build` (p95 ≤ 100 ms) and `framework.rebuild`
  (p95 ≤ 10 ms) budgets on phoenix-with-deps (ADR 0930).
- `fixtures/manifest.toml`: the phoenix-with-deps budgets line gains both metrics (ADR
  0930). For otp-lab-10k and log-flood-50k, `produced_by` names the new scenarios (ADR
  0931).
- These must land together: `check-budgets` wants every budget's fixture to list it.

## Not landed
- **A render test for the TESTS rows** (ADR 0940). ide-ui has no harness that renders a
  view in a test, so the nested-lock freeze was found by hand. A debug-build check that
  `exunit_ui::shared::lock` is not already held on the calling thread would catch the
  next one, but it needs a guard type that `debug_ui` (DBG-09's area) also uses.
- **A "Load metrics" button in the runtime details pane** that opens PROCESSES (ADR
  0935). It is a feature; the note now says what to do.
- **The links overlay beyond 10,000 processes, and more than 1,000 edges a frame** (ADR
  0936). The footer says how many of the subtree were asked for and that only the first
  1,000 edges on screen are drawn. Paging, or bundling the edges of one target into one,
  is for later, if anyone needs it.
- **The budgets on an unshared reference machine.** Every number here comes from a shared
  host at load 3–32, using paired runs. `runtime.graph.layout` (p95 ≤ 4 ms) and
  `log.flood.latency` (p95 ≤ 100 ms, 119.5 ms in one trial at load 23) have the thinnest
  margins.
- **The screenshot driver's own `screenshot` command on Linux.** It is gpui-kit's, and
  it is not implemented there. `import -window root` captures the whole Xvfb screen.
