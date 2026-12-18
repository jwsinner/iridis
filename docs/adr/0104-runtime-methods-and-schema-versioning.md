# 0104 — Runtime helper methods, typed host decoding, scale guards, additive schema versioning

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12 (input to RT-01..RT-04)

## Context
Spec §8.8.2 fixes the read-only operation set (applications, supervisor children, process
metadata, `sys:get_state` for supported behaviours, node list) and the limits; §8.8.4 fixes
the node list. The wire schema has to survive helper and IDE versions moving independently
(the helper is cached by content hash, ADR 0106; an IDE update may meet an older running
VM only within one session, but CI and users mix versions over time). The host decodes
up to 2,000 rows per refresh in the UI's refresh budget.

## Research
- `which_children` and `sys:get_state` cannot paginate; `supervisor:count_children` is O(1)
  for `simple_one_for_one`/`DynamicSupervisor` and cheap otherwise. Measured on OTP 29:
  `which_children` of 500 workers 61 µs, the full CHILDREN request 0.84 ms; PROCESSES
  over 544 processes 1.4 ms in the VM.
- A state snapshot copies the state into the worker (`sys:get_state` returns it as a
  message); for a process using hundreds of MiB that doubles its memory.
- Typed host rows that refer into the decoded `TermTree` (by `AtomId`/`NodeId`) avoid a
  `String` per field: decoding 2,000 rows to `ProcessList` costs 0.58 ms vs 0.45 ms for the
  tree alone (ADR 0100).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Six fixed methods with ETF-map params; responses as tuples/maps documented in `docs/protocol/runtime-helper.md`; typed decoders (`Children`, `ProcessList`, `StateSnapshot`) borrowing the term tree; scale guards with `confirm`; additive changes keep version 1** | Row tuples are compact; zero-copy rows on the host | Typed Rust API with doc comments; one schema doc; golden test | Explicit "confirm" prompts instead of a frozen VM | Tuple rows need care when extended (append only, decoders accept longer tuples) |
| One generic "eval this read-only MFA" method | — | Flexible | — | A remote-evaluation channel into the user's VM; spec §8.8.5 forbids generic evaluation |
| Maps for every row | ~1.4× bytes for 2,000 rows | Self-describing | — | — |

## Decision
Methods INFO, APPLICATIONS, CHILDREN, PROCESSES, STATE, NODES and events NODE_UP/NODE_DOWN
as specified in `docs/protocol/runtime-helper.md`. Scale guards: CHILDREN refuses more than
10,000 children (`count_children` first), STATE refuses processes above 64 MiB, each with
`TOO_LARGE` and a detail map, unless `confirm`. Behaviour detection never contacts the
target (ADR 0101). Host types: `NodeInfo`, `Applications`, `Children`, `ProcessList`,
`StateSnapshot`, `NodeSnapshot`, `NodeEvent`, `RuntimeError` (one variant per error code,
plus channel failures). Versioning: `schema` in INFO and the protocol version in HELLO;
additive changes only within version 1 (row tuples may grow at the end; decoders ignore
extra elements and unknown map keys; new methods are gated on capability bits).

## Reasoning
Performance: compact rows, zero-copy decoding, guards before the expensive call.
Developer experience: one typed API, errors as data. UI polish: the GUI can say exactly why
a node cannot expand or a snapshot was refused, and offer to confirm.

## Consequences
RT-02/RT-03 must surface `TOO_LARGE` as a confirmation prompt and `NOT_SUPPORTED` as a
disabled action. Limits are tunable per request; defaults follow spec §8.8.2.

## How to overrule
Methods and row shapes live in `iridis_helper_ops.erl` and `protocol.rs`; a breaking change
bumps the protocol version in both and in this document.
