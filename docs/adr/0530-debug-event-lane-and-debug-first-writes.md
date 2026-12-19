# 0530 — DEBUG events get their own lossless host lane, and the helper writes them before bulk answers

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0062, 0493, 0525

## Context
DBG-03 acceptance: "stop events are never dropped and are sent ahead of bulk answers; a
STOPPED sent during a 2 MiB PROCESSES answer is decoded before the answer completes".
Three facts of the A-11a channel stood in the way:
- **Frames are atomic** on the wire. A STOPPED cannot be put in the middle of a 2 MiB
  frame that is already being written.
- **Runtime sessions use `Overflow::DropNewest`** (ADR 0062). With the incoming queue full
  (1024 items, 4 MiB), every new event is dropped and counted, stops included.
- **Events queue behind the session's poller.** The runtime views take events from the
  incoming queue when the UI polls (`RuntimeSession::poll_events`). A stop waiting there
  waits for that poll.

The helper's connection process is the only writer. Worker results reach it as messages,
and debug events arrive as `{iridis_dbg_event, _, _}`, both in arrival order.

## Research
- Measured with the fake helper (`crates/ide-debug/tests/session.rs`). A 2 MiB PROCESSES
  answer is written, then a STOPPED behind it. The host reader reads the answer frame in
  about 1 ms and hands it to the requester's slot. The requester decodes it for about
  160–230 ms (debug build). The STOPPED, read next, is in the debug model 159–232 ms before
  that decode ends. So once the reader passes the frame, the requester decodes it on its
  own thread, and the reader is never blocked.
- Real helper on phoenix: see `docs/perf/dbg-03-session.md`.
- With 3,000 node events flooding a 4-item queue under DropNewest, all 300 stops still
  arrived (test `stops_are_never_dropped_when_the_event_queue_is_full`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Host lane for an event-method range (lossless, its own bounded queue and consumer) + helper flushes queued debug events before any answer ≥ 64 KiB** | Stop never waits for the poller or a bulk decode; one selective receive per bulk answer in the helper | Opt-in per `ChannelConfig`; other channels unchanged | Stops show while a big view refreshes | A full lane blocks the reader (TCP push-back), as `Overflow::Block` does |
| B. Split bulk answers into chunks so events can go between them | Stop waits at most one chunk | Protocol change for every bulk method; reassembly on the host | Same | Large change to A-11a for one consumer |
| C. A second socket for the debugger | Fully independent | Second auth, second handshake; the RuntimeRun lifecycle doubles | Same | Ordering between the two sockets is lost |
| D. Only raise the writer priority in the helper | — | Small | — | Still dropped by DropNewest; still queued behind the poller |

## Decision
**A.**
- **Host:** `ChannelConfig.priority: Option<PriorityLane { first, last, items, bytes }>`.
  - Events in the range bypass the incoming queue and the drop policy. They go into a
    bounded lane taken once with `Connection::take_priority_events()`.
  - The lane has items, a byte charge and an optional `set_notify` callback that runs
    on the reader after each push and once at the end.
  - When the lane is full the reader waits, after flushing its batch to the main queue,
    so TCP pushes back on the helper. Nothing is dropped.
  - If the consumer drops the lane, its events fall back to the incoming queue. The
    lane ends before the reader's final pushes to the main queue, so a consumer is never
    kept waiting by an idle poller.
- **Runtime sessions** (`channel_config()`): the lane covers events 0x0401–0x04FF. Bounds:
  1024 items, 16 MiB. That is eight of the largest frames; the engine's stops are bounded
  to 64 frames × 64 variables × 480 bytes. `RuntimeSession::take_debug_lane()` hands it to
  `ide-debug` as a `DebugLane`. Until then `take_debug_events()` drains it in place,
  keeping at most 4,096 events and counting the rest. DBG-02's raw tests use this.
- **Helper** (`iridis_helper`): before writing an answer of ≥ 64 KiB (`BULK_BYTES`), the
  connection process takes every `{iridis_dbg_event, _, _}` already in its mailbox
  (selective receive, `after 0`) and writes them first. The answer's sequence number is
  taken after them, so the host still orders the answer after those events.

## Reasoning
1. **Performance.** The stop is decoded on the debug worker while the bulk answer is
   decoded on its requester's thread. Neither waits for the other or for the UI's poll.
   The helper adds one mailbox scan per bulk answer and nothing per small answer.
2. **Developer experience.** One option on `ChannelConfig`; channels without it behave
   exactly as before (all A-11a tests unchanged).
3. **UI polish.** A breakpoint hit shows while the process table refreshes.

## Consequences
- A stop already behind a bulk frame on the wire waits for that frame's transfer, about
  1 ms for 2 MiB on loopback, but never for its decode.
- The lane must be taken (or drained) by someone. A runtime session takes it at accept
  and drains it into a bounded backlog until `ide-debug` takes it.
- Tests: `crates/ide-runtime/tests/host.rs` (lossless under DropNewest, order,
  push-back, notify, fallback); `crates/ide-debug/tests/session.rs` and `session_elixir.rs`.

## How to overrule
Set `priority: None` in `channel_config()`. Debug events then go through the incoming
queue like node events: lossy under DropNewest, and delivered when the UI polls.
