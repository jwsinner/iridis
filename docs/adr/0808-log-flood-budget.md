# 0808 — Proposed budget `log.flood` and fixture `log-flood-50k`

**Status:** accepted. Lead note (2026-12-23, O-01 merge): the fixture and both budgets were applied unchanged. The ticket named one `log.flood` budget; the split into frame and latency is accepted. Re-measure on an unshared host in the hardening window; a perf-e2e scenario around `IRIDIS_PERF_LOG_FLOOD` is a follow-up.
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0801, `docs/perf/o-01-readable-output.md`

## Context
The ticket proposes: 50,000 lines at full speed keep frame work p95 ≤ 8 ms, and new lines
show within 100 ms. `perf/budgets.toml` and `fixtures/manifest.toml` are lead-only, and
there is no log fixture.

## Decision
- Driver `IRIDIS_PERF_LOG_FLOOD=<file>` (ide-ui, release, under Xvfb): opens a readable
  view fed exactly like the console (a `LogBuf` appended by a thread at full speed in
  4 KiB chunks, the UI wake kicking `LogFeed`), and logs `perf: log.flood …` with frame
  work (the view's `render` plus its rows' processor, wall), line latency (append → first
  frame showing the chunk's last line, in the rows) and append cost; JSON to
  `IRIDIS_PERF_LOG_FLOOD_OUT`. `IRIDIS_PERF_LOG_FLOOD_RAW=1` is the console's Raw path.
- Proposed fixture (lead to add to `fixtures/manifest.toml`). The 50,000 lines are not
  stored: the driver repeats the committed flood sample (`IRIDIS_PERF_LOG_FLOOD_LINES`).
  It is `kind = "committed"`, because the manifest's `generated` kind means an
  `elixir_gen` spec.

```toml
[[fixture]]
name = "log-flood-50k"
kind = "committed"
path = "crates/ide-output/tests/corpus/elixir-1.20.5"
spec = "O-01 log.flood"
description = "log_flood_sample.log (a real phx.server flood on Elixir 1.20.5: requests, Ecto queries, two exceptions; 2,036 lines) repeated to 50,000 lines (3.89 MB, sha256 d73541e7cb35c5cd348d18a6fe6ba572b447f6f39fc1c3c6466c6c3738fafb28)"
licence = "LicenseRef-Proprietary (Iridis)"
size = "2,036 lines committed; 50,000 lines, 3.89 MB as driven"
budgets = ["log.flood.frame", "log.flood.latency"]
produced_by = "IRIDIS_PERF_LOG_FLOOD=crates/ide-output/tests/corpus/elixir-1.20.5/log_flood_sample.log IRIDIS_PERF_LOG_FLOOD_LINES=50000 target/release/iridis fixtures/library (equal to: for i in $(seq 25); do cat <sample>; done | head -n 50000)"
```

- Proposed budgets (lead to add to `perf/budgets.toml`):

```toml
# Readable output under a 50,000-line flood (O-01, ADRs 0800, 0801, 0808), release build:
# the readable view's own work per frame (render + the visible rows' layout) while the
# fixture is appended at full speed. Measured by IRIDIS_PERF_LOG_FLOOD=<fixture file>.
[[budget]]
metric = "log.flood.frame"
fixture = "log-flood-50k"
percentile = 95
unit = "ms"
threshold = 8.0

# Same driver: from a chunk's append to the first frame that shows its last line,
# recognised and in the rows.
[[budget]]
metric = "log.flood.latency"
fixture = "log-flood-50k"
percentile = 95
unit = "ms"
threshold = 100.0
```

## Alternatives considered
- **One combined metric.** Rejected: frame work and latency fail for different reasons
  (drawing vs feeding).
- **A stored 4 MB fixture.** Rejected: repeating the committed 2,036-line sample gives the
  same bytes (checked by SHA-256), and the repository stays small.
- **`kind = "generated"`.** Rejected: in the manifest that kind is checked against
  `elixir_gen`'s specs.

## Why
Measurable with the in-app driver like the other UI budgets; numbers in the perf doc.
