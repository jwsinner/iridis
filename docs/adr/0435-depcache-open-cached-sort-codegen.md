# 0435 — `depcache::open_cached` +1.28% Ir is a codegen change in std's sort for unchanged code; proposed waiver

**Status:** accepted by the lead at the P-08 merge (2026-12-18). The instruction gate compares against the merge base, so after this merge main is the new baseline; the waiver records why this merge passed.
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-08, under spec §13.0 · **Tickets:** P-08

## Context
`cargo xtask bench instr --package ide-index`, head (P-08) against its merge base
`e2445f2`, run twice with the same result:

- `ide-index::instr_depcache::depcache::open_cached.library_plus_8_deps`:
  2,296,222 → 2,325,550 Ir (**+1.28%**, the gate's limit is 1%);
- every other ide-index benchmark: within ±0.01%, including `keystroke_editor_path`
  (+0.01%), `highlight.window_60_lines` (+0.00%) and the `reparse_*` set (−0.00%).

P-08 does not change the code this benchmark runs. `git diff e2445f2 -- crates/ide-index/src/table crates/ide-index/src/depcache`
is empty. The benchmark loads a project and 8 deps from the dependency cache, which does
not touch `ParsedFile`, `highlight` or `editing`.

## Evidence
`callgrind_annotate --inclusive=no` of both runs' `callgrind.*.out`, per function, with
binary paths normalised:

| Function | Base Ir | Head Ir | Δ |
|---|---:|---:|---:|
| `<[Candidate]>::sort_by_key::<(u64,u64,u32), Shard::new::{closure#3}>::{closure#0}` | 48,897 | 210,552 | +161,655 |
| `<[Candidate]>::sort_by_key<…, Shard::new::{closure#3}>::{closure#0}>` (the sort body) | 238,906 | 92,458 | −146,448 |
| a symbol the annotator printed only as `<` | 4,508 | 20,018 | +15,510 |
| `sort_by_key` for `ColdMerge::run::{closure#10}` | 46,070 | 45,022 | −1,048 |
| every other function | | | ±300 in total |
| **Program total** | 2,296,222 | 2,325,550 | **+29,328** |

Practically the whole delta is in how rustc/LLVM split one monomorphized `slice::sort_by_key` between
the sort routine and its key closure, for the call `table.rows.sort_by_key(|r| row_key(r, rk))`
in `table/cold.rs` (unchanged). The profile builds with `codegen-units = 16` and thin LTO.
P-08 added ~500 lines to ide-index (`parsed.rs`), which changes how the crate is split
into codegen units and so the inlining decisions in other units. The program does the same
work: the same calls, the same comparisons. Only the inlining boundary moved.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Waiver for this benchmark, 1.5%, 30 days (proposed)** | No runtime change to fix | The gate stays at 1% for everything else | — | Hides a real regression on this path for 30 days. None is possible: the code is unchanged |
| B. Force inlining in `cold.rs` (a named `#[inline(always)]` key fn) | Might restore the old split, or move the change elsewhere | Edits unrelated hot code to please codegen | — | Fragile: the next change elsewhere can flip it again |
| C. `codegen-units = 1` for benches | Stable counts | Slower bench builds; changes every baseline | — | Workspace-wide profile change (lead's) |

## Decision
A. Proposed text for `perf/waivers.toml`:

```toml
[[waiver]]
benchmark = "ide-index::instr_depcache::depcache::open_cached.library_plus_8_deps"
allow_pct = 1.5
ticket = "P-08"
reason = "codegen only: std's sort_by_key for table/cold.rs Shard::new's (unchanged) key closure is split differently after ide-index grew; the whole +1.28% Ir is in that one instantiation (ADR 0435)"
created = 2026-12-18
expires = 2027-01-17
```

## Consequences
If the lead prefers C for all crates, this waiver is unnecessary. Until a waiver or C
lands, `cargo xtask bench instr --package ide-index` fails on this one benchmark.

## How to overrule
Reject the waiver and apply B or C.
