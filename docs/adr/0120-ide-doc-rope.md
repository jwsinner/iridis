# 0120 — ide-doc's rope: ropey 2.0.0-beta.1, the editor's own rope type

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-01, under spec §13.0 (lead agent reviews) · **Tickets:** B-01, B-02

## Context
B-01 needs a text structure for every open document: O(log n) edits and position
conversion on large files, an O(1) snapshot so saves and recovery snapshots stay off the
input path (tickets B-01 scope), and zero allocations per steady-state keystroke (§3.4).
The tickets allow adopting a permissive crate or writing one, justified by the
speed-of-light analysis (`docs/perf/b-01-doc.md`) and a benchmark. The GUI's editor
(gpui-kit 1.0.0 `EditorState`) already keeps its own rope (ADR 0031), so the choice also
decides whether the store and the editor can share one copy of the text (ADR 0121).

## Research
- **gpui-base 1.0.0** (`input/base/state.rs`) holds `text: ropey::Rope` and depends on
  `ropey = "=2.0.0-beta.1"` with features `metric_chars`, `metric_lines_lf`,
  `metric_utf16` (plus the defaults `metric_lines_lf_cr`, `simd`). Its `InputEditsEvent`
  hands subscribers the `Rope` after every edit; `EditorState::text()` borrows it.
- **ropey 2.0.0-beta.1** (MIT OR Apache-2.0): byte-indexed B-tree, leaves ≤ 1,024 bytes,
  ≤ 16 children, `Arc` nodes (clone O(1), `Send + Sync`), CRLF-aware line metrics, UTF-16
  and char metrics. No `append`/`split_off` in this beta: a large insert is chunked into
  ~1 KiB pieces inserted one by one. `slice()` summarizes the sliced range and
  `chunks()` allocates a node stack — both avoided on the keystroke path (B-01 uses
  `chunk()` lookups instead).
- **crop 0.4.3** (MIT): byte-indexed B-tree with gap-buffer leaves, `Arc` nodes, LF lines and
  optional UTF-16; no char metric.
- **ropey 1.6** (MIT): char-indexed; every byte offset would need a conversion. Not
  measured further.
- **Own rope / gap buffer**: a `String` gap buffer has the lowest keystroke cost but needs
  an O(n) copy per snapshot on the input thread (1 MB ≈ 40 µs per snapshot, plus memory
  for each queued copy); an own B-tree is weeks of work to reach ropey's robustness.
- **Measured** (`benches/instr_rope_compare.rs`, Callgrind instructions, 50k-line fixture of
  994 KB, steady state: the previous keystroke already split the leaf at the cursor):

  | Operation | ropey 2 (gpui features) | crop 0.4.3 |
  |---|---:|---:|
  | insert 1 char | 1,139 | 881 |
  | delete 1 char | 1,531 | 987 |
  | byte → line → byte | 1,064 | 805 |
  | clone, then insert (snapshot outstanding) | 3,411 | 3,004 |
  | insert 1 MiB | 8,636,043 | 2,059,945 |
  | build from 994 KB | 3,318,004 | 1,869,555 |

  ropey maintains five metrics (crop two) and rescans a modified leaf to recompute them,
  which is most of the gap.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. ropey 2.0.0-beta.1, same version and features as gpui-base** | Standalone 1.3–4× slower than crop. In the GUI the store adopts the editor's rope after each change (ADR 0121): no second rope edit, no second copy of the text, no rope build on open. GUI keystroke costs the store 1,417 instructions in total | One rope type across editor and store: B-02 passes `&Rope` around, positions agree with the editor's | Editor and store can never disagree on the text | Beta crate, pinned exactly by gpui-base; ide-doc must move in lockstep when gpui-kit upgrades |
| B. crop | Fastest standalone (keystroke ~880, 1 MiB paste 2.1 M) but the GUI then does every edit twice (editor's ropey + ours) and holds the text twice (~2× memory per open file) | Two rope types; conversions at the boundary | Divergence becomes possible; needs hash checks (spec §8.2 delta protocol) | — |
| C. Gap buffer (`String`) | Cheapest keystroke; O(n) copy per snapshot on the input thread | Simple | — | Violates "snapshots off the input path" for big files |
| D. Own B-tree rope | Could combine crop's speed with sharing only if gpui-kit adopted it | Weeks of work | — | Bugs in a core data structure |

## Decision
Option A: `ropey = "=2.0.0-beta.1"` with gpui-base's feature set (`metric_chars`,
`metric_lines_lf`, `metric_utf16`), re-exported as `ide_doc::Rope`/`ide_doc::ropey`.

## Reasoning
1. **Performance.** The keystroke that matters is the GUI's: the editor already pays for a
   ropey edit, and sharing the type turns the store's work into recording the change
   (1,417 instructions, 0 allocations) instead of a second rope edit plus a second copy of
   the text. Opening a file in the GUI skips the store's rope build (3.3 M instructions on
   the fixture). Standalone ropey is slower than crop, but the headless path (edits to
   documents without a view) is not latency-critical and is still ~0.4 µs per keystroke.
2. **Developer experience.** One type, one line model (`LineType::LF`, as gpui-base and
   ide-index), byte offsets everywhere; nothing to convert in B-02.
3. **UI polish.** The editor's text *is* the canonical text: no divergence and no resync
   flashes.

Accepted overheads (recorded in `docs/perf/b-01-doc.md`): ropey's 1 MiB insert is ~11×
the floor on the headless path; delete and view sync sit at ~10–12× the keystroke floor
(still ~0.4 µs). Both are design-review triggers per §3.3 that this record answers.

## Consequences
- gpui-kit upgrades that change ropey must update `crates/ide-doc/Cargo.toml` in the same
  commit and rerun `cargo xtask bench instr --package ide-doc`. If gpui-kit ever leaves
  ropey, the store still works headless; B-02 then applies the editor's edits with
  transactions instead of adopting its rope (ADR 0121, fallback).
- `benches/instr_rope_compare.rs` keeps the comparison reproducible (crop is a
  dev-dependency only).
- If a final ropey 2 adds `append`/`split_off`, use them for large inserts.

## How to overrule
Swap the rope inside `ide-doc` (all ropey use is in `crates/ide-doc/src/`), make B-02 apply
edits instead of adopting (ADR 0121 option B). Public API changes: `ide_doc::Rope` becomes
the new type; `ViewEdit::after` becomes the editor's replacement text.
