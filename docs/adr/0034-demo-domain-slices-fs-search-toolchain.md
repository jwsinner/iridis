# 0034 — Demo domain code lives in ide-fs, ide-search and ide-mix slices, not in ide-ui

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-04

## Context
The demo needs:

- a project walk with skip rules
- conflict-safe saving
- a fuzzy matcher for three pickers
- an Elixir toolchain probe

The spec assigns these to `ide-fs`, `ide-search` and `ide-mix`. Those crates' full tickets
come later.

## Research
- **Walk:** a hand-rolled `read_dir` walk into a flat pre-order arena (`Entry{parent,
  subtree_end, depth, is_dir}` plus a name table). It skips `_build`, `.git`, `deps`,
  `node_modules` and `.elixir_ls`, and walks `fixtures/library` in 0.2 ms. The `ignore`
  crate would add gitignore semantics plus a dependency and its parallel walker, which we
  don't need at demo scale.
- **Save:** `write_text_checked` compares a `FileStamp` (mtime + length) and writes via temp +
  rename, falling back to in-place when rename is denied (Windows sharing violations).
- **Fuzzy:** we considered `nucleo-matcher`, `fuzzy-matcher` and our own fzf-v1-style
  scorer. Ours is under 300 lines, tests included:
  - it has a basename bonus;
  - it does no allocation per candidate (a hot crate, per ADR 0006);
  - it filters with a top-N limit of 200.

  At demo scale (hundreds to thousands of candidates per keystroke) it isn't measurable
  against nucleo. nucleo's strength is multithreaded matching over millions of candidates
  with streaming, which we don't need yet.
- **Probe:** `elixir --version` runs on a background thread with a timeout.
  - Windows tries `.bat`/`.cmd`/`.exe` and uses `CREATE_NO_WINDOW`, so no console flashes.
  - The result is `Found{version, otp}`, `Broken{reason}` or `NotFound`.
  - The status bar shows "Elixir not found" for `NotFound`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Minimal slices in the spec's crates, tested there | Flat arenas; no per-candidate allocation | ide-ui stays view code; real tickets extend these crates | n/a | Slices must grow into the full designs (watching, gitignore) |
| B. Everything inside ide-ui for now | Same | Fast tonight, then has to be moved | n/a | Domain logic tied to GPUI |
| C. `ignore` + `nucleo` now | Parallel walk; best-in-class matcher | Two more dependencies before their tickets research them | n/a | Pre-empts those tickets' decisions |

## Decision
Option A. Each crate has unit tests:

- ide-fs: 5
- ide-search: 3
- ide-mix: 3

ide-ui depends on them through narrow APIs: `walk`, `read_text`, `write_text_checked`,
`FuzzyMatcher::filter` and `probe_elixir`.

## Reasoning
1. Performance: arenas and allocation-free scoring from the start.
2. Developer experience: the domain code builds and tests without a GPU or a window.
3. UI polish: n/a.

## Consequences
- File watching, gitignore and walk truncation limits beyond the current cap belong to the
  ide-fs tickets.
- Swapping in nucleo stays a local change behind `FuzzyMatcher`.

## How to overrule
Replace the crate internals. The ide-ui call sites are a handful of functions.
