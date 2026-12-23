# 0866 — Problems explains Expert's diagnostics; what O-02 computes when, and what it costs

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02, N-01 · **Related:** ADRs 0696, 0837, 0839, 0850, 0861, 0865; `docs/perf/o-02-actionable-errors.md`

## Context
- N-01 left one item open: Problems should show its plain-language explanation for
  Expert's diagnostics, as the editor popover does. C-22 added a details pane for it
  (ADR 0839), and ADR 0837 said where the explanation belongs.
- O-02's budget line says nothing may run on the edit path, and suspects are found lazily.
  `edit.input` must not regress.

## Decision
- **Problems details pane:**
  - For an Expert diagnostic (one without a tool issue), it shows N-01's note card
    (`learn_ui::explain::note_card`) under the message, plus a **Go to Suspect** button.
  - The explanation is computed when the row is shown in the pane, not on the diagnostics
    path, and kept in a one-entry cache keyed by the message.
  - Credo's and Dialyzer's rows keep their check docs (C-22).
- **What runs when:**

  | Trigger | Work | Thread |
  |---|---|---|
  | F4 or a Go to Suspect button | one analysis of one entry, failure or diagnostic | background executor |
  | the card needs a clause comparison and an app runs | one CLAUSE_MATCH | the app's VM |
  | Ctrl+. | the cursor line's diagnostics → fixes; Expert's `codeAction` (waited for ≤ 350 ms) | background executor, Expert |
  | a C-10 recompile turns to Error | one analysis, 300 ms later | background executor |
  | a Problems row shown in the pane | N-01's explanation of its message | UI thread, cached |
  | a keystroke, a diagnostics update, an output line | **nothing** | — |

- **Measured** (`docs/perf/o-02-actionable-errors.md`):
  - one analysis takes 0.7–19.9 ms on the worker;
  - CLAUSE_MATCH takes about 2.4 ms;
  - the Ctrl+. list appeared after 17.2 ms with Expert's answer included;
  - `edit.input` over 8 order-swapped paired release runs: work p95 median 6.07 ms (main) vs
    6.12 ms (branch), 0.36 vs 0.37 frames, 0 lost frames. That is within the run-to-run
    spread, and unchanged.
- **No protected-file change is proposed.** No budget is added: the work is on demand,
  off the UI thread, and in the tens of milliseconds at most.

## Alternatives considered
- **Analyse every error entry as it arrives**, so a suspect is ready before F4. Rejected.
  A log flood (O-01's `log.flood.*`) would pay for analyses nobody asks for, and the
  on-demand cost is already far below what a person notices.
- **Explain every Problems row when diagnostics arrive.** Rejected for the same reason:
  hundreds of rows, of which one is read.

## Consequences
- The failed-recompile banner is the one eager analysis. It runs once per failure, because
  its text needs the suspect line (ADR 0865).
- A future `perf-e2e` scenario could time F4 → card on the phoenix fixture. It isn't
  proposed now, because `perf/*.toml` belongs to the lead and the cost is small.
