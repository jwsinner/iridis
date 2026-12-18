# 0202 — CI: the fixture scans gate again, and cover the grammar patch (proposed text for a protected workflow)

**Status:** proposed (needs the lead agent: `.github/workflows/ci.yml` is protected)  
**Date:** 2026-12-18 · **Decided by:** implementing agent (Claude) under spec §13.0 · **Tickets:** A-03, A-10

## Context
ADR 0184 added the `fixtures` job with the step "Scanner agrees with tree-sitter on the
fixtures" as `continue-on-error: true`, because of the scanner's `not in?(…)` bug
(phoenix_pubsub `tracker/state.ex`). That bug is fixed: `scan_diff` over
`phoenix-with-deps` + `umbrella-with-deps` reports **4,525 files, 0 differing** (5 files
with tree-sitter errors, as before, reported but not compared).

ADRs 0200 and 0201 add two opt-in corpus checks that belong in the same job:
`tests/reserved_end.rs` (patched and unpatched trees are identical on valid files) and
`tests/incremental.rs::corpus_body_edits_match_full_extraction` (edit-local refresh equals a
full extraction). Locally the three take 3 s, 7 s and 21 s in release.

The job only runs when `fixtures/`, `xtask/src/fixtures.rs` or the workflow change. The
scanner and the grammar patch live in `crates/ide-index/src/`, so a change there doesn't
trigger the scans that check it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Gate the scan again, add both corpus checks, trigger the job on scanner, grammar and refresh changes too** | Regressions in the index's hot paths are caught on real code before merge | ~30 s more in a job that already fetches 190 MB; only on relevant changes | — |
| B. Only remove `continue-on-error` | Same for the scanner; the patch and refresh are checked only on committed fixtures | Smallest change | — |
| C. Leave as is | A scanner regression shows as a yellow step nobody reads | — | — |

## Decision (proposed)
Option A. In `.github/workflows/ci.yml`:

**1.** In the `changes` job, replace the `fixtures` filter line

```yaml
          fixtures='^(fixtures/|xtask/src/fixtures\.rs|\.github/workflows/ci\.yml)'
```

with

```yaml
          fixtures='^(fixtures/|xtask/src/fixtures\.rs|crates/ide-index/src/(scan/|grammar|reextract\.rs|extract\.rs|parsed\.rs)|crates/ide-index/tests/(scan_diff|reserved_end|incremental)\.rs|\.github/workflows/ci\.yml|Cargo\.lock)'
```

**2.** In the `fixtures` job, replace the last step

```yaml
      - name: Scanner agrees with tree-sitter on the fixtures
        # Known failure until ide-index fixes `not in?(…)` (docs/perf/a-03-fixtures.md).
        continue-on-error: true
        run: |
          IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
            cargo test --release -p ide-index --test scan_diff -- --ignored --nocapture
```

with

```yaml
      - name: Scanner agrees with tree-sitter on the fixtures
        run: |
          IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
            cargo test --release -p ide-index --test scan_diff -- --ignored --nocapture
      - name: Reserved-`end` lexer patch leaves valid trees unchanged (ADR 0200)
        run: |
          IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
            cargo test --release -p ide-index --test reserved_end -- --ignored --nocapture
      - name: Edit-local symbol refresh equals a full extraction (ADR 0201)
        run: |
          IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
            cargo test --release -p ide-index --test incremental -- --ignored --nocapture
```

No change to `perf/budgets.toml` or `perf/waivers.toml`: `index.reparse` now meets its
budget (p95 0.10 ms on `parse-3k`) and there is no waiver to remove.

## Reasoning
1. **Performance.** `index.reparse` depends on the grammar patch staying effective and
   correct. Real-code checks are the only ones that would notice a subtle change, for example
   a grammar upgrade that changes the layout (the patch then switches itself off) or that
   relies on `end` as an identifier somewhere.
2. **Developer experience.** The checks run only when the code they cover changes. The
   `Cargo.lock` trigger catches a tree-sitter or grammar bump. A failure names the file.
3. **UI polish.** Not affected.
