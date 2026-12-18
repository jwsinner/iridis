# 0111 — Splitting time-to-work stages into IDE overhead and toolchain time

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-13

## Context
tickets.md §3.2: every TTW and S2F metric is split into *IDE overhead* (gated by budgets)
and *toolchain time* (Mix, compiler, Expert; tracked, not gated). The split has to be
computed from one trace per run, on every OS, without profilers.

## Research
- What runs outside the IDE's own code on each stage's critical path (ADR 0110 markers):
  - s1, s2: nothing. The status-bar `elixir` probe (untrusted) and the project resolve
    (trusted) run concurrently but no s1/s2 work waits for them.
  - s3: `ide_mix::resolve` (trusted: version manager if any, one `elixir -e` probe,
    ≈150–400 ms), then Expert from spawn to its first useful definition answer (engine
    boot, project build, indexing).
  - s4: the same resolve, then the ExUnit formatter (`elixirc`, ≈0.4–1 s on first use per
    toolchain; a directory check afterwards).
- Inside `resolve`, the IDE's own part (declaration files, `PATH` search, version files) is
  well under 1 ms (ADR 0051); counting the whole call as toolchain time misattributes less
  than a millisecond. Likewise the formatter's cache check (a few `stat`s) is counted as
  toolchain time when nothing is compiled.
- Inside the Expert span, the IDE adds (a) process spawn (OS, counted as toolchain: it is
  the price of running the toolchain) and (b) up to one probe interval (100 ms) between
  Expert being able to answer and the IDE asking. (b) is IDE behaviour inside a toolchain
  span; it is bounded and documented rather than subtracted (nothing in the trace says when
  Expert *could* have answered).
- Spans can overlap (resolve finishes before Expert spawns, but formatter and Expert run
  concurrently), so summing them would double-count; the stage's critical path is what the
  user waits for.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Toolchain intervals as paired phases; per stage, the **union** of its listed intervals clipped to the stage is toolchain time, the rest IDE overhead | Exact for sequential critical paths, conservative (never negative) with overlap | Stage → interval list in `perf/e2e.toml`; trace shows the spans in Perfetto | — | A span off the critical path listed by mistake would inflate toolchain time: lists are per stage and reviewed |
| B. Subtract every toolchain span in the trace from every stage | — | No config | — | Wrong for s1/s2 (concurrent probe) |
| C. Sum of listed spans | — | — | — | Double counts overlap |
| D. CPU-time accounting of child processes | Accurate CPU, wrong wall clock | Per-OS APIs | — | Not what the user waits for |

## Decision
Option A.
- Phases `toolchain.resolve.start/end`, `lsp.expert_spawned` → `lsp.expert_ready`,
  `exunit.formatter.start/end` (`Phase::toolchain_span()` pairs them). Trace files carry them
  as instants (authoritative) and, since format version 2, as `cat: toolchain`,
  `ph: X` complete events for viewing.
- Stage interval lists (`perf/e2e.toml`): s1, s2: none (all IDE overhead; still reported as
  `.ide`/`.toolchain` so every stage has the triple); s3: resolve + Expert; s4: resolve +
  formatter.
- Results: `ttw.sN.<state>` (stage), `ttw.sN.<state>.ide`, `ttw.sN.<state>.toolchain`, with
  `total = ide + toolchain` per sample. An interval still open at the stage end is clipped to
  it.

## Reasoning
Performance: the budgets gate what the IDE controls, so the split must not let toolchain
variance hide IDE regressions, nor charge the IDE for Mix. The union over the critical
path's intervals is the user-visible toolchain wait. Developer experience: the split is
declared next to the scenario, visible in Perfetto, and needs no OS tooling.

## Consequences
- S2F scenarios (later tickets) reuse the same mechanism (compile, test run spans).
- When C-05 lets the IDE schedule builds, an IDE-caused delay before a toolchain span starts
  remains IDE overhead, which is the intent.
- The ≤ 100 ms probe cadence inside s3's Expert span disappears with C-04 (definition on
  user request, or a readiness signal from Expert).

## How to overrule
Edit the `toolchain` lists in `perf/e2e.toml`, or change `evaluate()` in
`xtask/src/perf/e2e.rs` (e.g. to option C); results files keep raw phases, so old traces can
be re-evaluated.
