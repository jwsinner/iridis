# 0250 — Phase D refined into tickets D-01 to D-04, each split into core and GUI

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase D core, under spec §13.0 · **Tickets:** D-01, D-02, D-03, D-04

## Context
tickets.md §7.4 listed Phase D as four epics (test model, runner and reruns, failure cockpit,
stale tests on save) to be refined after their prerequisites landed. They have: A-11 (formatter,
events, rerun commands; ADRs 0090–0094), A-10/ST-01 (describe/test blocks in `ide-index`),
C-02 (application model), C-05 (job queue with `reserve`, ADR 0170) and C-01's trust tokens
(ADR 0191). The GUI crate is owned by another lane while this work happens, so the split
between what a core crate can finish and what needs `ide-ui` has to be explicit, or the
tickets cannot be called done by anyone.

## Research
- Spec rows: TE-01 (discovery and reconciliation, runtime-discovered labels, unmapped tests),
  TE-02 (targets, umbrella directories, streaming, failures persist, cancel never a pass),
  TE-03 (failure fields; a cancelled or blocked rerun keeps the prior failure), TE-04 (seed
  semantics of the two rerun actions, plus rerun all failed), W2 (panel content, Copy
  reproduction), §8.7 (states, filters, bounded diff, no unbounded `Inspect`), §8.8.2 (event →
  rendered p95 ≤ 250 ms), G5, G10; T6/TE-05 adopted by ADR 0004.
- The Phase C tickets' format (Depends on / Crates / Spec / Budgets / Goal / Scope /
  Acceptance) and ADR 0170's GUI checklist pattern (core crate README lists ordered GUI steps).
- What exists: `TestRun` per run, `RerunCommand` for the three TE-04 actions, `Run` with
  cancel; nothing for static discovery, a cross-run catalog, run targets, queue integration,
  failure-panel data or stale runs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One ticket per epic, each with *core* and *GUI* acceptance lines; core done independently** | Performance acceptance (discovery, per-event cost, `s2f.test`) lands with the core, measured without a GUI | Agents can finish and merge the core while the GUI lane is busy; the GUI gets a data API and an ordered checklist | The GUI ticket part is small: render data, wire buttons | Two merges per ticket |
| B. Separate core and GUI tickets (D-01a/D-01b …) | Same | Eight tickets; dependencies doubled | Same | Numbering drifts from the spec's §10.1 table |
| C. Keep epics; implement without tickets | — | No acceptance to check against | — | Scope creep |

## Decision
Option A. tickets.md §7.4 now holds D-01 to D-04 in the Phase C format. Choices made while
refining, all keeping the spec's meaning:

- **D-01 identity** is app + module + ExUnit test name (the name ExUnit builds), not file and
  line: lines move with every edit above a test, names do not (ADR 0252).
- **D-01 unknowns**: tests the text cannot name (interpolated names, comprehensions,
  `doctest`, other macros) are flagged *unknown until runtime*, then become
  *runtime-discovered*, per TE-01 (ADR 0251).
- **D-02 "failed only"** is a run target built from the catalog's current failures as explicit
  locations, the same rule as ADR 0094's "rerun all failed", so it is exact and independent of
  Mix's `.mix_test_failures` manifest (ADR 0253).
- **D-03 diff** is token-level over the bounded inspected strings the formatter sends; a
  structural term diff needs a schema addition (ADR 0091) and is out of scope (ADR 0254).
- **D-04 policy** (ADR 0255): debounce, coalesce, defer to user runs, cancel itself when the
  user starts one, off by default, trusted only. The budget value is a proposal (ADR 0256);
  `perf/budgets.toml` is changed only by the lead.

## Reasoning
1. **Performance.** The parts with performance acceptance (discovery over large trees, the
   per-event model update, the save-to-result overhead) are core code and can be measured with
   benchmarks and real Mix runs now, before any rendering exists.
2. **Developer experience.** A core lane can finish without touching `ide-ui`; the GUI lane
   gets a plain-data API and an ordered checklist instead of a design to reverse-engineer.
3. **UI polish.** Panel content is fixed as data (W2 fields, truncation markers, origins), so
   the GUI work is presentation.

## Consequences
- The core of D-01 to D-04 is implemented in `crates/ide-exunit`; the GUI checklist is in
  `crates/ide-exunit/README.md`.
- tickets.md §0's detail-level note says Phase D is refined.

## How to overrule
Split the tickets (option B) by moving each *GUI* block into its own ticket; no code changes.
