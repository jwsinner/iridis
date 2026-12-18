# 0364 — `format.time` budget: IDE overhead of one Format Document, p95 ≤ 16 ms on `large-file-10k` (proposal)

**Status:** proposed (touches the protected `perf/budgets.toml` and `fixtures/manifest.toml`)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-07, under spec §13.0 · **Tickets:** C-07 (budget: new `format.time`, IDE overhead)

## Context
C-07 adds `format.time`, the IDE's overhead. Per tickets.md §3.2 and ADR 0111 the formatter
itself (Expert or the BEAM runner) is external time, tracked but not gated: 1–3 ms (Expert,
small files), 0.35 s (runner), 5–7 s (Expert, a 10k-line file with a third of its lines to
fix). The IDE's part is everything else between "the formatter answered" and "the buffer
shows the result": decoding the answer, planning the minimal edit (ADR 0361), mapping the
cursors and applying the edit.

## Speed-of-light analysis
```text
Operation:          one Format Document of a 10k-line file whose formatter changes a third
                    of its lines (2,976 whole-line edits, Expert's answer 385 KB of JSON)
Data volume:        261 KB buffer, 270 KB formatted text, 10,051 lines
Minimal work:       one pass over the answer (JSON) and splice; one pass over both texts
                    to find the changed lines (hash per line) and a diff over ~3k changed
                    lines; one copy of the edited span
Hardware bounds:    i7-11850H; memcpy ~10 GB/s; scalar JSON ~0.5-1 GB/s; line hashing
                    ~2-4 GB/s
Floor:              385 KB / 0.75 GB/s = 0.5 ms decode + 0.1 ms splice + 530 KB / 3 GB/s
                    = 0.2 ms hashing + ~0.5 ms diff = ~1.3 ms
Target:             <= 5x floor (~6.5 ms); budget p95 <= 16 ms (3x the measured p95)
Data layout:        session thread keeps the document text and line index (ADR 0080), so
                    no re-index; plan uses imara-diff's interned lines
Known overheads:    serde_json into lsp_types::TextEdit (one String per edit); histogram
                    diff over every line between the first and last change
```

## Measurements
`cargo run --release -p ide-lsp --example format_overhead` (200 runs each, the
formatter's answer simulated deterministically: the generated fixture is the "formatted"
text, the buffer is it with five lines in fifteen de-indented and `", "` doubled on two;
Expert-style whole-line edits). Machine load average 10–14 from other lanes.

| Step | p50 | p95 | max |
|---|---|---|---|
| rope → String | 0.05 ms | 0.07 ms | 0.09 ms |
| answer decode + splice | 1.79 ms | 1.87 ms | 1.94 ms |
| plan (line diff → one edit, 1,003 hunks) | 3.05 ms | 3.16 ms | 3.24 ms |
| map cursor + apply | 0.23 ms | 0.25 ms | 0.27 ms |
| **format.time (sum)** | **5.13–5.24 ms** | **5.29–5.42 ms** | 5.4–6.8 ms |
| same file, 5 lines changed | 1.12–1.15 ms | 1.18–1.20 ms | 1.2–1.4 ms |

p95 ÷ floor ≈ 4.1×. In the app (optimized debug build, `format …` log line), the UI-thread
step that the example cannot drive, gpui-kit's `replace` plus the highlighter reparse, is
4.5–5.1 ms for 5 changed lines (after ADR 0361's split reparse; ~95–103 ms before) and
65–73 ms for a whole-file reformat with 1,093 hunks. That step is not part of this budget;
it belongs to the editor (`edit.*` metrics) and should be gated by a perf-e2e scenario once
the harness can send a format command.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. p95 ≤ 16 ms on large-file-10k, a third of the lines (chosen)** | 3× headroom; catches a 3× regression in decode or plan | Deterministic, no toolchain, runs in seconds | The result paints within a frame of the answer for normal files |
| B. p95 ≤ 2 ms on the 5-line case | Tighter on the common case | Misses regressions proportional to the number of hunks | — |
| C. End-to-end including the formatter | Dominated by the BEAM (0.35–7 s) | Flaky; needs a toolchain; not IDE overhead | — |

## Proposal (exact text)
Append to `perf/budgets.toml`:

```toml
# Formatting, IDE overhead above the formatter (C-07, ADR 0364): decoding the formatter's
# answer, planning the one minimal edit and mapping the cursor, for a Format Document of
# large-file-10k with a third of its lines changed (2,976 Expert-style whole-line edits,
# simulated deterministically); the formatter's own time is excluded. Measured by
# `cargo run --release -p ide-lsp --example format_overhead` until a perf-e2e scenario
# records the GUI's `format` log span.
[[budget]]
metric = "format.time"
fixture = "large-file-10k"
percentile = 95
unit = "ms"
threshold = 16.0
```

In `fixtures/manifest.toml`, the `large-file-10k` entry's budgets line becomes:

```toml
budgets = ["edit.open", "format.time"]
```

No hot-crate change: ide-doc is already hot (`reformat.rs` uses no `format!`, std maps or
locks); ide-lsp's decode runs on the session thread once per format.

## How to overrule
Change the threshold or the fixture in the TOML above before applying it.
