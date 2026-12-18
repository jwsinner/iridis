# 0296 — Node list: own node follows distribution started after attach; reconnects tested

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-05

## Context
§8.8.4 is the canonical node-list specification; A-12 implemented its data side
(`NodeTable`: snapshot + nodeup/nodedown reconciliation in the helper's sequence order,
deduplication, generations; ADR 0104) and tested an unnamed VM, a named VM with a visible
and a hidden peer, and a nodedown. Two cases were left: an application that starts
distribution itself after the helper attached (`Node.start/2` in the user's code — allowed,
since "distribution exists only if the user's run configuration started it"), and a peer
that disconnects and reconnects (the generation rule).

## Research
- The helper's INFO (attach time) says "distribution disabled"; a later NODES snapshot
  reports `node()` and `alive` as they are now. Whether events subscribed before
  distribution started are delivered does not matter for correctness: the table reconciles
  every snapshot with the events, and a peer a snapshot lists that the table has as
  disconnected counts as a reconnect (A-12). The gated test drives the reconnect through
  snapshots.
- RT-01's header showed the attach-time node, which would keep saying "distribution
  disabled" after the app started distribution.
- Peers in the test are started by the test (`erl -sname … -setcookie …`); the dev VM gets
  its cookie from its own command line (`elixir --cookie`), so no cookie file is written or
  read by the IDE or the helper.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Header takes the node table's own entry once a snapshot exists; INFO only until then** | No extra request: the node list refresh already carries it | One source of truth | Header and table agree | — |
| B. Re-request INFO on every refresh | One more request | Two sources | Same | Drift between them |
| C. Leave the header at attach time | — | — | Wrong after `Node.start` | Spec violation in RT-01 |

## Decision
Option A: `RunStatus::node` and `distribution_disabled` come from `NodeTable::own()` when a
snapshot has been applied in this session, else from INFO. No helper change: the helper
still never starts distribution, connects, issues RPC or reads cookies (A-12's static
import check stays the guard).

## Reasoning
1. **Performance.** Nothing added on the wire.
2. **Developer experience.** The GUI reads one header; the reconciliation rules stay in one
   place (`nodes.rs`).
3. **UI polish.** The header changes from "distribution disabled" to the node name as soon
   as the user's code starts distribution and the node list is refreshed.

## Consequences
- Acceptance: `phase_e::e05_node_list_follows_distribution_and_counts_reconnects`
  (distribution started by the app updates the table and header; a peer that connects,
  leaves and returns has generation 2), plus A-12's `node_list_*` tests.
- The test relies on an `epmd` already running or started by the peer's `erl -sname`
  (as any distributed dev setup does).
