# 0102 — Bounded terms: limits applied before encoding, `'$iridis'` markers, fair-share byte budget

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12 (input to RT-02, RT-03)

## Context
Spec §8.8.2: terms are structured, type-tagged and bounded (depth 8, 100 elements per
collection, 4 KiB per binary, 1 MiB per response); exceeding a limit is visible, never
silent; no custom inspection of large or effectful terms. Bounding must happen in the
helper before encoding (the whole point is not to copy a 500 MiB state into a binary).

## Research
- `erlang:external_size/1` gives the exact ETF size of a leaf cheaply; for containers it
  walks the whole term, so it is used only on leaves and on final process rows.
- Depth-first truncation with a global byte budget shows the first branch of a large state
  in full and nothing else. Giving each child an equal share of the parent's remaining
  budget, and passing unused share on to later siblings, shows the whole top-level shape
  with deep parts cut evenly. Measured: bounding the benchmark state (ADR 0100) to 1 MiB
  takes 0.98 ms on OTP 29.
- Funs carry their environment (closures may capture secrets and large data); `erlang:
  fun_info/2` gives module, name and arity without copying it.
- A user tuple that happens to start with the marker atom would be ambiguous.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Markers as ordinary tuples `{'$iridis', Kind, …}` inside a normal term; fair-share budget; user tuples starting with `'$iridis'` wrapped as `escaped`; host decodes markers to first-class `Term` variants** | One pass over the kept part only; result encodes with `term_to_binary` | Markers are visible in the golden file and tests; the host never sees a raw marker tuple | The viewer shows "… 50 more", "binary, 5,000 bytes (4,096 shown)", "depth limit" in place | Approximate cost estimates (headers), result within budget + a small constant |
| Separate side table of truncation paths | Same | Two structures to keep consistent | Harder to render inline | Path encoding is itself unbounded |
| `io_lib:format("~P", …)` / Inspect with limits | Cheap | Loses types; Inspect runs user protocol implementations (effectful) | Text only | Spec forbids custom inspection |

## Decision
`iridis_helper_term:bound/2` with defaults depth 8, 100 elements, 4,096 bytes per binary,
1 MiB budget (per-request overrides for depth/elems/bin/budget are clamped). Marker kinds:
`more` (collection cut, partial kept, omitted count), `depth`, `budget`, `binary` (prefix
kept, total size), `bitstring`, `bigint` (integer whose encoding exceeds the binary limit),
`fun` (module, name, arity), `masked`, `masked_url` (ADR 0103), `escaped`. Improper lists
keep their tail. Structs keep `__struct__` in front. The response carries `truncated` and
`masked` flags; the frame's TRUNCATED flag is set too. Small identifiers (child ids,
modules lists, monitor targets) use `bound_small/1` (depth 3, 16 elements, 256 bytes).

On the host, `TermTree::decode` (arena: nodes, children, bytes, interned atoms) maps every
marker to a `Term` variant (`Cut`, `BigIntOmitted`, `Masked`, `MaskedUrl`, `Fun`, and
`omitted`/`total` fields on collections and binaries); its depth limit is 128 and every
length is checked against the remaining input before allocation.

## Reasoning
Performance: work proportional to what is kept, not to the state's size. Developer
experience: one term shape end to end, pinned by `crates/ide-runtime/tests/data/golden.etf`
(written by `iridis_helper_bench:golden/0`). UI polish: exact, inline truncation.

## Consequences
New marker kinds are additive (protocol version 1 decoders treat an unknown `'$iridis'`
tuple as a plain tuple). Limits tune in Phase E (spec §8.8.2).

## How to overrule
Change `iridis_helper_term` and the marker decoding in `term.rs`; update the golden file.
