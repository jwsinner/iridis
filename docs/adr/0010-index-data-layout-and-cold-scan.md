# 0010 — Index data layout and cold-scan concurrency

**Status:** accepted; concurrency part superseded by [0072](0072-cold-index-pipeline-parallelism.md)  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10

## Context
tickets §3.4 requires interned `u32` IDs, sorted arrays, no string-keyed maps and no
per-item allocation in hot crates; parallelism only where the floor analysis shows a
CPU-bound task. The table must answer `Module.function/arity` (LS-01) and feed quick-open
(B-04) with a compact candidate list.

## Research
- Cold index of the Elixir stdlib: reading + one byte scan of 8.7 MB costs 0.66 ms (warm
  cache, 16 threads); single-thread tree-sitter parse + extract costs 1,036 ms. The work is
  ~1,500× CPU-bound, so parallel parsing pays; reads are negligible.
- Per-file extraction: a full tree walk cost 2.5 ms at 3k lines (over budget once added to the
  reparse). Function bodies are most nodes and can only contain `~H` regions; a `memmem`
  scan of the body bytes for `~H` (tests: also `defmodule`/`defprotocol`/`defimpl`) skips
  them: 0.46 ms. The pruned walk is checked to equal an exhaustive walk on all fixtures and on
  1,102 corpus files.
- Candidate rows carry module, name, file, line, col, kind, arity range, dependency flag;
  quick-open scoring reads module and name together, then file and line for the hit.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| Names: own open-addressing interner (arena + `u32` slots) | One allocation pattern, no per-name heap objects | ~120 lines, unit-tested | — | — |
| Names: `HashMap<String, u32>` | Per-name allocation | Familiar | — | Banned in hot crates (ADR 0006) |
| Rows: 24-byte array-of-structs `Candidate`, sorted by (module, name, arity) via string ranks | Lookup is binary search; quick-open scans one contiguous array reading most fields per row | One type to pass around | — | — |
| Rows: struct-of-arrays | Better if a loop read one field only | Many parallel `Vec`s | — | Not the access pattern |
| Concurrency: `std::thread::scope`, one worker per core, atomic chunk counter (8 files), per-worker parser/buffer/shard | 6.5× on 8 cores | No new dependency | — | — |
| Concurrency: rayon | Same speed | Extra dependency for one loop | — | — |
| Per-file symbols: spans into the source text, not interned | Zero allocation on reparse | Names resolved via `ParsedFile::slice` | — | Tables must intern when ingesting |

## Decision
Own interner; AoS `Candidate` rows sorted by string rank; `std::thread::scope` workers with
global file IDs assigned from the sorted walk (deterministic output); per-file facts as `Span`s
into the text; body pruning by byte scan.

## Reasoning
Performance: zero Rust allocations on keystroke paths (asserted by `tests/alloc.rs`); lookups
are O(log n); cold index scales across cores. DevX: no new dependencies beyond `memchr`;
deterministic tables make golden tests possible.

## Consequences
`SymbolTable::finish()` must be called after adding or removing files (debug-asserted). The
cold index stays far above its floor (≈ 240× warm cache): that is A-10b's job.

## How to overrule
Rows can be split into SoA inside `table.rs` without changing the public `Candidate` view;
rayon can replace the scope in `workspace.rs` in a few lines.
