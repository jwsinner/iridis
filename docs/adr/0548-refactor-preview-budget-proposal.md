# 0548 — Proposed budget `refactor.preview`: request to preview p95 ≤ 250 ms on phoenix-with-deps (exact TOML for the lead)

**Status:** accepted; the lead applied the `refactor.preview` budget and listed it on `phoenix-with-deps` at the C-19 merge (2026-12-19).
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19

## Context
The ticket asks for a measure of request-to-preview on phoenix-with-deps and a proposed
`refactor.preview` budget as exact TOML. Request-to-preview runs on a worker: list the
project, plan, diff every changed file. On hexpm (1,488 source files, 5,749 project files
read through the needle filter) the gated timing test gives, in a release build (median of
7, load average 7–10 on 16 cores):

| Request | Files / edits | List | Plan | Diff | Total |
|---|---|---|---|---|---|
| Rename module `Hexpm.Accounts.Organizations` → `Teams` | 62 (2 moved) / 347 | 1.7 ms | 93.8 ms | 4.2 ms | **99.5 ms** |
| Rename function `get_role/2` → `role_of` | 23 / 123 | 1.8 ms | 76.5 ms | 1.6 ms | **79.7 ms** |
| Rename function `Repo.transaction/1` (refused: not defined in the project) | 0 | 1.9 ms | 102.1 ms | 0 | **104.0 ms** |
| Rename variable | 1 / 2 | 1.5 ms | 3.4 ms | 0.1 ms | **5.0 ms** |
| Pipe → nested calls | 1 / 1 | 1.5 ms | 2.3 ms | 0.1 ms | **3.9 ms** |

A module rename's plan splits into: the seeds (aliases written in quotes) 21 ms, `use`
providers 33 ms, and references 43 ms.

## Decision
Propose a p95 of 250 ms, about 2.5× the slowest measured median. That leaves room for a
loaded machine and the 90 ms typing debounce, which is not counted. Exact text:

```toml
# Refactoring (C-19; ADR 0548): request to preview on a worker, i.e. list the project's
# files, plan the rename (facts, `use` injections, references) and diff every changed
# file. Renaming Hexpm.Accounts.Organizations (62 files, 347 edits, 2 moves), the
# widest of the measured requests. Gated test hexpm_request_to_preview_timings, release
# build: median 99.5 ms at load ~8 (module), 79.7 ms (function), 5.0 ms (variable).
[[budget]]
metric = "refactor.preview"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 250.0
```

and in `fixtures/manifest.toml`, the `phoenix-with-deps` entry's `budgets` list gains
`"refactor.preview"`:

```toml
budgets = ["index.cold", "fs.walk", "search.quickopen", "search.project", "mem.idle", "index.open_cached", "open.warm", "app.browser.cold", "refactor.preview"]
```

## Consequences
The harness metric is the gated test's total, since the GUI's log line adds the debounce
and the frame. A harness runner (`IRIDIS_PERF_REFACTOR`) can follow, like the other
e2e metrics. Until then `cargo xtask perf check-budgets` validates the TOML only.
