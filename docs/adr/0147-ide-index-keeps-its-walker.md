# 0147 — One walker? ide-index keeps its streaming `list_sources` walk for now

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-03, A-10b follow-ups

## Context
ide-index's cold scan walks with its own depth-first `list_sources` (ADR 0070–0072): it
streams `.ex`/`.exs` paths to scanner workers *while* walking (the walk is hidden behind
scanning: ≈ 0.6 ms of the Phoenix set's 3.1 ms), includes `deps/`, skips a fixed list and
does not read `.gitignore`. ide-fs now has the authoritative ignore semantics (ADR 0140).

## Research
- Two walks of the same tree on open: ide-fs's (≈ 6.5 ms for 10k entries) and the index's
  (sources only, ≈ 1 ms on the Phoenix set, overlapped with scanning). The second walk
  costs ≈ 1 ms of kernel time on a warm cache.
- Feeding the index from ide-fs's finished tree would serialize the two (index waits for
  the whole walk) and lose ADR 0072's overlap; a streaming callback in ide-fs's walker
  would be needed to keep it, and ide-index (hot) would depend on ide-fs (hot), whose API
  is new.
- The semantic difference: the index also indexes `.ex` files in git-ignored directories
  (e.g. `tmp/`), which is mostly harmless and sometimes wrong.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep both walkers now; ide-index adopts ide-fs's ignore rules later (follow-up), either by accepting a file list from the tree when one exists or through a streaming walk API** | Keeps ADR 0072's overlap; ≈ 1 ms duplicate kernel work | No cross-crate churn while both crates are new | — | Ignored-but-source files are indexed meanwhile |
| B. ide-index consumes `ProjectTree` files now | Serializes walk then scan (+ ≈ 1–6 ms to `ttw.s2`) | One walker | — | Couples hot crates before the API settles |
| C. ide-fs exposes a streaming walk now and ide-index switches | Best of both | Changes ide-index outside this ticket's scope | — | Touches ADR 0072's tested pipeline |

## Decision
Option A; follow-up ticket: "ide-index: honor ide-fs ignore rules" (use
`ide_fs::ignore` for filtering in `list_sources`, or a streaming `ide_fs` walk that keeps
the overlap; decide with measurements).

## Reasoning
1. **Performance.** A keeps the index's measured overlap and costs ≈ 1 ms of kernel work.
2. **Developer experience.** No churn in a hot, recently tuned pipeline from a ticket that
  does not own it.
3. **UI polish.** —

## Consequences
B-05 (project search) and B-04 (quick-open) take their file lists from the tree.

## How to overrule
Pick C and schedule it with the ide-index owner.
