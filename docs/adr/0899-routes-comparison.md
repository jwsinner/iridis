# 0899 — Comparing static routes with `mix phx.routes`: what counts as agreement

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0892, 0898

## Context
The acceptance says the routes match `mix phx.routes` on the phoenix fixture. The view
should say whether the static list agrees and point at the rows that don't.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Replace the static rows with Mix's | — | loses the source links and pipelines | — | — |
| B. Match row by row (verb, path, module, action for controller and live rows), first unused match in order; classify the rest | O(n·m) on hundreds of rows: microseconds | the static rows stay, with a per-row verdict | a status line "Matches mix phx.routes (N routes)" or "N differ from mix phx.routes", and a mark per row | — |

## Decision
B. `compare(statics, mix)` returns:

- `matched`: (static, mix) pairs.
- `not_in_dev`: static rows under a condition false for dev, or one the rules can't
  decide, that Mix did not print. This counts as agreement and is shown as "Not in dev".
- `only_static`: rows Mix should have printed and did not.
- `from_macro`: Mix rows under a `Macro` row's path (a library macro's expansion). This
  counts as agreement and is listed under the macro row.
- `only_mix`: Mix rows nothing predicted.

`agrees()` holds when `only_static` and `only_mix` are both empty.

## Consequences
- Gated result on the fixture plus overlay: 28 matched, 1 not in dev, nothing else, on both
  toolchains.
- The view keeps Mix's output. When the facts change, the rows are rebuilt and compared
  again against it until the next check, so an edit to the router shows as "only static" or
  "only Mix" rows until Check is run again.
- Each row shows its verdict: confirmed, not in dev ("Not in dev: <condition>"), only
  static, from a macro (listed under the macro row), or only Mix (at the end).
