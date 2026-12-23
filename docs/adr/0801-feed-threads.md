# 0801 — Recognition runs on feed threads; the console's reader threads are unchanged

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0342, ADR 0809

## Context
"Recognised incrementally, per line, off the UI thread", and the console's append cost
must not regress. The console's reader threads append to `LogBuf` under a mutex and wake
the console through a bounded(1) channel.

## Decision
- The readable model (`readable::model::Readable`: output, rows, expansion, filter, open
  term trees) sits behind a mutex. Feeds push into it in batches of at most 256 lines
  per lock hold and relayout, then wake the view through their own bounded(1) channel.
  The first log.flood runs used 2,048: the view's frames during the burst waited up to
  7.7 ms for the lock. With 256 the worst frame was 3.8 ms, and the steady frames went
  from 0.33 to 0.17 ms. Line latency was the same (`docs/perf/o-01-readable-output.md`).
- **Console (`LogFeed`):** the reader threads are untouched. The console's UI wake-up,
  which already fires on output, kicks the feed thread; it copies the new *complete* lines
  from `LogBuf` (by absolute index, skipping lines the cap dropped) and pushes them. The
  open last line is drawn from `LogBuf` at the end of the list.
- **Bytes (`BytesFeed`):** the RUN dock sends the bytes that arrived since the last frame
  (by version), the generators and New Project send lines; ANSI and CR are handled by
  `clean::Splitter`, as `LogBuf` does.
- **Handler (`HandlerFeed`):** the LOG_READ poll thread (ADR 0797).
- Lock order is never nested the other way: feeds take `LogBuf`'s lock and release it
  before the model's; the view takes the model's, then `LogBuf`'s for the tail line.

## Alternatives considered
- **Recognise on the reader threads.** Rejected: adds the recogniser's cost to the append
  path the ticket says must not change.
- **Recognise on the UI thread per frame.** Rejected: a flood batch would cost a frame.
- **A channel of lines from the reader threads.** Rejected: copies every line on the
  reader thread and changes its code.

## Why
The append path is byte-for-byte what it was; the cost moved to a thread that can fall
behind without blocking anything.
