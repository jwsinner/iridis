# 0009 — Syntax highlighting with a range-limited QueryCursor, not tree-sitter-highlight

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-10

## Context
The GUI needs highlight spans for the visible range on every frame that changes
(`edit.input` ≤ 1 frame, `edit.open` ≤ 16 ms). Spec §8.3 assumed lezer in a webview for
display; with a native frontend the host's tree-sitter tree is the source.

## Research
Measured on a generated 3,042-line file (`examples/bench_index.rs`, release, i7-11850H):

| Approach | Cost per call |
|---|---|
| `tree-sitter-highlight` 0.27 over the file (it has no range API and reparses the source on every call) | 24 ms p50 |
| `QueryCursor::captures` with `set_byte_range` over a 60-line window, painting captures into a reused byte buffer | 0.20 ms p95 (0.28 ms at 50k lines) |

`tree-sitter-highlight` resolves overlaps as "innermost node wins, later pattern wins for the
same node" (`highlight.rs`, 0.27.3). Sorting captures by (start, end descending, pattern) and
painting in that order reproduces those semantics; `highlights.scm` from the grammar crates
is written for them.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. QueryCursor over the visible range + paint buffer | 0.2 ms per window, independent of file size; zero steady-state allocations | ~150 lines of code we own | Same captures as upstream; HEEx layer added | Must track upstream semantics by hand |
| B. tree-sitter-highlight | 24 ms per call at 3k lines, grows with file size; reparses | Off-the-shelf, injections built in | Same | Blows the frame budget on large files |
| C. Highlight whole file once per edit and cache | One full pass per edit (~ms), then free | Cache invalidation | Same | Memory per open file; latency on large files |

## Decision
Option A. `Highlighter::highlight(&ParsedFile, range, &mut Vec<HighlightSpan>)` returns
sorted, non-overlapping spans with a small `HighlightKind` enum. `~H` regions are parsed with
tree-sitter-heex (included ranges) and cached per document version; Elixir inside HEEx `{...}`
is unstyled for now.

## Reasoning
Performance first: B is 100× slower than A at 3k lines and gets worse with size. DevX: one
call, plain data, no callbacks. UI polish: same colouring as upstream queries.

## Consequences
Follow-up (UI polish): Elixir highlighting inside HEEx expressions (a second injection layer).

## How to overrule
Swap `highlight.rs` for a tree-sitter-highlight wrapper keeping `HighlightSpan`/`HighlightKind`;
the GUI does not change.
