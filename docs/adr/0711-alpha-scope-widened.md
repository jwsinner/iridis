# 0711 — Alpha scope widened: table-stakes gaps and an interactive supervision graph

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** founder (direction), lead (the list), under spec §13.0 · **Tickets:** B-07, O-01, O-02, C-09b, C-22, C-23, E-06, DBG-06, DBG-09 · **Related:** spec §2.3 (alpha boundaries), ED-01, VC-01, §2.3 "Out: graph visualizations (alpha uses lists and trees)", Preview 1 list; ADR 0710

## Context
The founder: "a lot of the features seem like a no brainer to have and I need this alpha to land hard". He also proposed a second view of the supervision tree and processes, "more of a graph or interactive tree people could move stuff around in or filter and search".

Checking the code against the spec turned up these gaps:
- **Editor splits:** ED-01 lists "split" as alpha P0, but there are no split groups. V-01's `:vsp` waits on them.
- **Git:** VC-01 is read-only. Stage, commit, blame and branch switching go through the terminal. Every IDE the testers know does these in the window.
- **Credo and Dialyzer:** the spec's Preview 1 has them. Elixir teams run Credo on every change.
- **Route explorer, HEEx navigation and Ecto schemas and migrations:** Preview 1 and the Phoenix and Ecto rows. A Phoenix tester meets these daily.
- **Debugger:**
  - Line fidelity for pipelines and one-line funs (DBG-06). Idiomatic Elixir is pipelines, so stepping that skips them undercuts the headline feature.
  - Debugging the already-running Phoenix app without a restart (DBG-09).
- **Supervision graph:** the spec put graphs out of the alpha. The founder is overruling that. It is the most visual expression of "built for the BEAM" and the screen people will share.

## Decision
- These tickets move into the alpha, in this order after the running work and V-02:
  1. B-08 split groups (named B-07 when this ADR was written; B-07 is the themes ticket);
  2. E-06 interactive supervision graph;
  3. O-01 readable output (added the same day, founder: "make error outputs easier to read rather than the usual flood");
  4. O-02 actionable errors: go to the suspect line, evidence-based fixes (added the same day);
  5. C-09b git writes and blame;
  6. C-22 Credo and Dialyzer;
  7. DBG-06 line fidelity;
  8. DBG-09 debug the running app;
  9. C-23 Phoenix routes, HEEx navigation, Ecto schemas and migrations.
- Each is held to the same gates as everything else:
  - perf budgets in paired runs;
  - a journey added to `cargo xtask journeys` where the feature is user-facing;
  - the redaction canaries;
  - the macOS and Windows checks.
- After the last feature merges, the alpha gets a **hardening window** with no new features:
  - the 2-hour soak;
  - journeys and crash cases on macOS and Windows;
  - the quiet-machine `edit.input` rerun;
  - the known-limitations page regenerated;
  - release notes updated.
- **Still post-alpha:**
  - FW-01–04 (founder, 2026-12-23);
  - L-01–04, Erlang and Gleam;
  - DBG-11, remote nodes;
  - DBG-12, the OTP 27/28 debugger fallback. Revisit DBG-12 if testers can't use OTP 29; the toolchain installer can provide it.

## Alternatives
- **Ship the current scope and iterate.** This is lower risk. But testers who find no splits, no commit button and no Credo will judge the editor as unfinished before they reach the BEAM features. The founder wants the alpha to land.
- **Pull in everything marked later.** Erlang and Gleam, framework adapters and remote attach each widen the support matrix and the cross-platform check load. That load is the real bottleneck: most features already wait on macOS and Windows checks. Rejected.
- **A force-directed process graph instead of a tidy tree.** It looks lively, but it is unstable between refreshes, which breaks the mental map. It is also O(n²) per step without approximation, and slow at thousands of processes. E-06 uses a tidy tree, with force layout only for a small selected neighbourhood (links and monitors).

## Consequences
- **Throughput:**
  - More agent work before the alpha, about 9 more ticket slots.
  - The weekly usage limit already stopped all agents once (2026-12-22). The order above puts the highest-value items first, so a stop costs the least.
- **Cross-platform checks:** the founder's macOS and Windows check list grows. Each ticket's demo README section carries its check steps.
- **Spec divergence:** spec §2.3 (graphs out) and VC-01 (terminal for stage and commit) are superseded for the alpha by this ADR.
