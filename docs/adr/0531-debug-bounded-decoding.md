# 0531 — DEBUG payloads are decoded with explicit bounds into a per-message text arena

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0493, 0524, 0525

## Context
DBG-03: "bounded decoding on workers with fuzz tests; malformed and oversized payloads fail
cleanly". The engine already bounds what it sends (64 frames, 64 variables, 480-byte
previews; ADR 0524). The host must not trust that: a newer helper, a bug, or a corrupted
frame could carry anything. `ide-runtime`'s `TermTree` parses ETF with a depth limit (128)
and length checks against the remaining input. It is the only ETF parser in the tree.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `TermTree` parse, then a typed walk with `Limits` (payload, frames, variables per frame, bytes per text, total text, list items); all strings copied into one arena per message (`Text` + `TextRef` spans); every cut sets `truncated`** | One allocation for all strings of a stop; the model holds `Arc<Stop>` | Typed structs; `Shape("key")` errors name what was wrong | Cut previews end in "…" and are marked | Two passes over the bytes |
| B. Decode into owned `String`s per field | Hundreds of small allocations per stop | Simple | — | — |
| C. A streaming decoder without `TermTree` | One pass | A second ETF parser to fuzz and keep in sync | — | — |

## Decision
**A.**
- `ide_debug::decode::Limits` defaults: payload 4 MiB, 256 frames, 256 variables per frame,
  8 KiB per text, 1 MiB total text, 4,096 list items. These are well above the engine's
  bounds, so a normal stop is never cut.
- The size check comes first: an oversized payload is refused before any parse
  (`TooLarge`).
- Invalid ETF gives `Etf(..)`, which covers bad tags, short input, impossible lengths and
  nesting deeper than 128. Valid ETF of the wrong shape gives `Shape(name)`. Unknown keys
  are ignored, so the schema can grow (additive).
- Texts are decoded as lossy UTF-8 and cut on a char boundary. A frame or variable over a
  limit is counted in `omitted`. The message is then `truncated`.
- Decoding runs on the session's worker (events) and its waiter (answers). It never runs
  on the UI thread.
- A decode error is counted in `Stats::decode_errors`. The session continues.

## Reasoning
1. **Performance.** A stop of 64 frames decodes into four allocations: the arena, frames,
   variables and the tree. The `TermTree` is dropped after the walk.
2. **Developer experience.** proptest fuzzing (`tests/fuzz.rs`) checks that no input
   panics. The inputs: arbitrary bytes, ETF-shaped garbage, bit flips and truncations
   of valid payloads, payloads beyond every bound, deep nesting, and lengths of 2³²−1.
   It also checks that whatever decodes stays inside the limits.
3. **UI polish.** Truncation is explicit, never silent (spec §8.8.2).

## How to overrule
Change `Limits::default()`. A different decoder would need the same fuzz suite to pass.
