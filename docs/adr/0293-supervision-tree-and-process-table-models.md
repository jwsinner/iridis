# 0293 — Supervision tree and process table: persistent models, child identity, restart detection

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-02

## Context
RT-02 needs dead and restarted states visible, omitted counts, and a searchable list; G6
needs dead/restarted PIDs handled. A restart is only visible by comparing one refresh with
the previous one, so the host needs models that live across refreshes — which the
incremental refresh (ADR 0292) needs anyway. The hot-crate rules (ADR 0063) apply: no std
`HashMap`, no `format!`, nothing allocated per row on steady paths where avoidable.

## Research
- What identifies a child: OTP's child id (unique per supervisor) for static children;
  `DynamicSupervisor` and `simple_one_for_one` report `undefined` for every child, so the
  only identity there is the PID — a restarted dynamic child is, observably, an exit plus a
  new child. Child ids are arbitrary terms (atoms, tuples, binaries); hashing the decoded
  term (atoms by text) gives a stable key without keeping the term.
- Restart: same id, different PID, or `restarting` in between. Previous PID and a count per
  session are what a user needs to see it happened.
- Exited children: if a child disappears, showing it once as exited and removing it on the
  next refresh lets the user notice without the tree filling with tombstones.
- Node ids: the GUI keeps selections and expansion across refreshes; indices into a `Vec`
  are reused when nodes are removed, so ids need a generation.
- Process table: rows keyed by PID, sorted, so a delta (sorted by the helper's walk order)
  merges in O(n + d) and lookup is a binary search; names and MFAs are interned once
  (open-addressing FNV-1a table, ADR 0063-compatible) so search compares interned text.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Arena tree with generational ids, child key = hash(id term) or PID for `undefined`; sorted-Vec process table with merge-apply and interned symbols** | Refresh of an unchanged supervisor touches nothing; 500-child apply ≈ 2.6 M instructions incl. decode; 2,000-row delta apply 0.17 M | Stable ids across refreshes; plain data for the GUI | Restart badges, exited-once rows, change highlights | Hash collisions of child ids within one supervisor (64-bit; ignored) |
| B. Rebuild the tree each refresh, diff in the GUI | Rebuild cost each time | GUI does the bookkeeping | Selection lost on refresh | Restart detection in UI code |
| C. Key dynamic children by position | — | — | Wrong: positions shift when one exits | Misreports restarts |

## Decision
Option A (`crates/ide-runtime/src/helper/model/`):

- `SupervisionTree`: nodes `Application → TopSupervisor → Child(Worker|Supervisor)`;
  `TreeNodeId { index, generation }`; per node: label, registered name, module, PID,
  `ChildState` (`Running`, `Restarting`, `NotRunning`, `Exited`), `restarts`,
  `previous_pid`, `is_supervisor`, `expanded`, `Expansion` (`Pending`, `Listed`,
  `Refused { count, limit }`, `Failed(..)`), `total`/`omitted`, `first_seen`/`changed`
  refresh numbers. `plan()` lists expanded supervisors with their stamps;
  `apply_children` merges an answer (or `Unchanged`) and detects restarts against the last
  PID; `expand_all(max_depth)`; `dump` for tests. `refresh_tree` drives it with ≤ 16
  requests in flight.
- `ProcessTable::new(stream)`: rows sorted by `PidKey`, `apply` merges full or delta
  answers (refusing a delta for another base), `search(query, &mut Vec<u32>)`
  case-insensitive over name, PID text and functions; `ApplyStats` (received, same, added,
  removed). `refresh_processes` drives it, retrying once in full after a base mismatch.

## Reasoning
1. **Performance.** An idle refresh changes nothing in the models; applying a 20-row delta
   to 2,000 rows is 0.17 M instructions, a full 2,000-row apply 0.61 M (decode 11.5 M is the
   larger part and only paid for full answers); the tree's 500-child decode+apply 2.6 M.
   (`benches/instr_runtime_models.rs`.)
2. **Developer experience.** The GUI holds `TreeNodeId`s and `PidKey`s across refreshes and
   renders fields; nothing to diff. Tests read `dump()` text.
3. **UI polish.** Restarted and exited states, previous PIDs and change highlights come
   with the data.

## Consequences
- Acceptance: `phase_e::e02_tree_detects_restarts_exits_and_new_children`,
  `e02_incremental_process_table_equals_full`, unit tests in `model/`.
- A restarted dynamic child appears as one exited plus one new row (by design: OTP gives it
  no other identity).
