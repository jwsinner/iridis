# 0577 — TermView shows any bounded part: `ViewPart` and `TermPart`

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** ADRs 0294, 0524

## Context
E-03's `TermView` pages a process state (`StateSnapshot`, with pid and behaviour) through
STATE paths. Debugger values (variables, evaluation results, watches) are the same bounded,
masked terms, paged by the same path steps over VALUE. `StateSnapshot` cannot take a
debugger value: it requires a pid and a `Behaviour` that the UI matches exhaustively.

## Decision
- `TermView<P: ViewPart = StateSnapshot>`: `ViewPart` gives the tree, the root, `masked`
  and `remaining`. `StateSnapshot` implements it, so every existing use compiles unchanged.
- `ide_runtime::helper::TermPart`: a bounded value decoded from
  `#{value, truncated, masked, remaining}`, sharing its tree (`Arc<TermTree>`) with the
  answer it came in (an EVALUATE answer holds several results).
- `PathStep::write` is public: `ide-debug` encodes VALUE paths with it.

## Consequences
- The variables panel reuses the state inspector's rows, cut markers, "N more" pages and
  masking display; a `FetchRequest`'s `path` and `offset` go to `fetch_value`.
