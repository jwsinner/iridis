# 0290 — Phase E refined into tickets E-01 to E-05, each split into core and GUI

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-01, E-02, E-03, E-04, E-05

## Context
tickets.md §7.5 listed Phase E (BEAM workspace, W1) as five epics: runtime sessions,
supervision and process model, state inspector, runtime → source, node list. Their
prerequisite, A-12 (the Erlang helper, the typed requests, the node table; ADRs 0100–0106),
has landed, as have trust tokens (C-01, ADR 0191) and the job queue (C-05). The GUI crate is
worked by another lane, so — as for Phase D (ADR 0250) — what a core crate can finish and
what needs `ide-ui` has to be explicit.

## Research
- Spec rows RT-01 (instrumented or plain; node name or "distribution disabled"; versions,
  uptime, connection state; stop/detach leave no owned processes; the UI says why the
  helper did not load), RT-02 (applications → tree, searchable process list, manual
  refresh, §8.8.2 limits with omitted, dead and restarted states), RT-03 (explicit request,
  bounded view, timeout and unavailable states), RT-04 / §8.8.4 (the node table, never
  connect), §8.8.1 (helper loading and failure), §8.8.2 (limits; "sampling is on demand";
  refuse beyond tested scale unless confirmed; no atoms from untrusted strings; masking),
  §8.8.3 (compiled-source label with the difference), §10.1's E rows, G6, G12, G13, and
  §9.1 "runtime refresh (500-process fixture) within ~1 s".
- What A-12 left: one-shot requests, `RuntimeListener::launch`, `RuntimeSession`, the node
  table with generations. Missing: a run object with states and identity, any model that
  survives a refresh (so no restart detection), any way to refresh without re-reading
  everything, lazy fetching of cut terms, source association.
- tickets.md §7.7 records the founder's request to stop re-checking everything when only a
  little changed (dirty bits rather than a full re-diff). For the runtime view that is the
  refresh itself, so it became part of E-02 (ADR 0292) rather than a later backlog item.
- Format: the Phase C/D ticket shape (Depends on / Crates / Spec / Budgets / Goal / Scope /
  Acceptance), *core* and *GUI* lines (ADR 0250).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One ticket per epic, *core* and *GUI* lines; the core includes the models and incremental refresh** | Refresh cost, helper overhead and inspector latency measured in the core against a real VM before any GUI | Core lane finishes without `ide-ui`; GUI lane gets models plus an ordered checklist | GUI work is rendering and wiring | Two merges per ticket |
| B. Core = thin request wrappers; models in `ide-ui` | Diffing and restart detection written in the UI crate, untestable without a window; nothing to benchmark headless | GUI lane designs the models | — | Restart detection is where bugs hide; testing it needs a VM, not pixels |
| C. Separate incremental-refresh ticket after E-02 | Full refresh ships first, then is replaced | Two passes over the same code | — | Protocol churn |

## Decision
Option A. tickets.md §7.5 now holds E-01 to E-05. Choices made while refining, all keeping
the spec's meaning:

- **E-01** is a `RuntimeRun` object (ADR 0291) whose states include every way to end up
  uninstrumented, because RT-01 requires saying why; a missing helper directory is never
  injected (it would abort the VM's boot).
- **E-02** includes the incremental refresh (ADR 0292) and the tree/table models with
  stable identities and restart detection (ADR 0293). Refresh stays manual (§8.8.2); the
  incremental path makes a manual refresh cheap, it does not add polling.
- **E-03** adds path and page fetches so the view is lazy beyond the first snapshot
  (ADR 0294).
- **E-04** adds a `SOURCE` request and a host-side link with the §8.8.3 differences
  (ADR 0295).
- **E-05** is mostly A-12's table; what remained is following distribution started after
  attach and a reconnect test (ADR 0296).
- Budgets: values proposed with exact TOML in ADR 0297; `perf/budgets.toml` is changed only
  by the lead.

## Reasoning
1. **Performance.** Everything with a cost — the helper's work inside the user's VM, the
   bytes on the wire, the host's decode and model update — is core code; refresh cost on
   10,000 processes, helper idle cost and inspector latency are measured now
   (docs/perf/e-runtime.md) instead of after a GUI exists.
2. **Developer experience.** The core lane can finish and merge alone; the GUI lane gets
   plain-data models (`SupervisionTree`, `ProcessTable`, `TermView`, `RunStatus`,
   `SourceLink`) and an 8-step checklist in `crates/ide-runtime/README.md`.
3. **UI polish.** What the UI shows (states, markers, labels, reasons) is fixed as data, so
   the GUI lane spends its time on layout and interaction.

## Consequences
- The GUI parts of E-01..E-05 are open and scheduled by the lead.
- A perf-e2e scenario for the refresh replaces the gated test as the budgets' source when the
  GUI exists (checklist step 8).
