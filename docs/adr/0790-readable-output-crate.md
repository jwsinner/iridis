# 0790 — Readable output is a GPUI-free crate whose entries partition the raw lines

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0342 (console), C-17, D-03

## Context
O-01 turns console, job and test output into entries (a crash card, a request with its
queries, a compile error with the errors it caused) and keeps the raw text "one toggle or
one copy away". The console, the RUN dock, the generators' and New Project's output, test
logs and pasted text all need the same recognition, and the acceptance tests must run
without a window.

## Decision
- A new crate, `crates/ide-output` (not hot; depends on ide-exunit, ide-mix and
  ide-runtime): line cleaning (`clean`), recognition and grouping (`model::Output`),
  frames, terms, masking, the flattened rows (`rows`) and the words drawn (`display`).
  The UI (`crates/ide-ui/src/readable/`) only draws.
- **Entries partition the lines.** Every kept line belongs to exactly one entry, in order;
  an entry is a `Range<u64>` of absolute line numbers into the text the model keeps
  (4 MiB, trimmed by halves at an entry boundary, like the console's own buffer). The raw
  text is therefore the input exactly; Raw mode and Copy read it back. The corpus tests
  assert the partition on every recording.
- Entries are built incrementally, one line at a time; nothing re-scans earlier text.

## Alternatives considered
- **Recognise in the UI crate.** Rejected: the corpus tests would need GPUI, and the
  console, dock and pasted text would each grow their own copy.
- **Entries that own copies of their text.** Rejected: doubles memory on a flood and makes
  "raw identical to the input" a property to test rather than a consequence.
- **Entries as a tree that can reorder lines** (e.g. a request's lines gathered under it).
  Rejected for storage: grouping is a view over the partition (`parent`, `children`), so
  raw order stays the program's order.

## Why
Performance first: one pass per line, no copies, bounded memory. The partition makes the
"raw text identical to input" acceptance criterion structural.
