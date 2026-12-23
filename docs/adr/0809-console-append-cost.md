# 0809 — Console append cost: measured as the reader thread's lock and push per chunk, Readable vs Raw

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0801, ADR 0808

## Context
The ticket requires the console's append cost unchanged in paired runs. O-01 leaves the
reader threads' code unchanged, but the feed thread now takes `LogBuf`'s lock to copy
lines, which could make the reader wait.

## Decision
- Metric: the reader's time per 4 KiB chunk for `lock` + `LogBuf::push` (p50, p95, total),
  recorded by the `log.flood` driver's appending thread.
- Pairs: the same release binary, alternating `IRIDIS_PERF_LOG_FLOOD_RAW=1` (no feed
  thread, the buffer drawn as before O-01 — main's console path) and the default
  (Readable: feed thread copying under the lock). Results in
  `docs/perf/o-01-readable-output.md`.

## Alternatives considered
- **A main build with the driver patched in.** Rejected for this run: a second release
  build of ide-ui on a disk at 94 %; the Raw path is main's console code unchanged, and
  `LogBuf::push` is the same code in both.

## Why
Isolates the one way O-01 could slow the append (lock contention) with everything else
equal.
