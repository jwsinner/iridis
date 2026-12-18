# 0060 — Framed channel concurrency: blocking std threads, no async runtime

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11a, under spec §13.0 (lead agent reviews) · **Tickets:** A-11a (used by A-11, A-12)

## Context
The host side of spec §8.5's framed channel runs one session per child VM (a test run, a dev
VM): one listener, at most one live connection, occasionally a reconnect. It must never block
its callers (the UI thread issues requests), must bound every queue, and must work identically
on Linux, macOS and Windows. ide-runtime is UI-independent (tickets T9), and the rest of the
core is synchronous (`ide-proc`, ADR 0011). The frontend (GPUI, ADR 0003) has its own executor.

## Research
- Expected scale: one or two sessions at a time (test VM, dev VM), a few hundred requests per
  minute, event bursts of up to ~10k/s (ExUnit). No fan-out to many peers.
- std `TcpStream` supports per-call read timeouts (authentication deadline), `try_clone` (one
  reader thread, one writer thread) and `shutdown` from another thread to wake a blocked
  `read` on all three OSes (std's `close_read_wakes_up` test runs on Windows too). A blocking
  `accept` is woken by connecting to the listener.
- std `mpsc::sync_channel` gives bounded queues with `try_send` (fail fast) and blocking `recv`
  with timeout. Measured on the reference machine: per-item hand-over cost 222 ns/event,
  dominated by waker registration; batching hand-overs per socket read cut it to 72 ns
  (`docs/perf/a-11a-channel.md`).
- tokio 1.x: MIT, would add a runtime and its dependencies (mio, socket2 and others) and an
  async API that callers on GPUI's executor would have to bridge.
- mio 1.x: MIT; a single poll thread for all sessions; on Windows it emulates readiness over
  AFD/IOCP. Hand-written state machines for partial reads/writes and timers.
- Measured round trips (loopback, same machine): raw blocking sockets 8.2 µs for a 16-byte
  request; through the channel 13.2 µs (two thread hops).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. std threads: acceptor per session, reader + writer per connection, bounded std channels** | Small request 1.6× the raw socket RTT; 1 MiB response 1.5×; events 2.25× floor (batched); 3 threads per session, idle when quiet | Synchronous API usable from any thread; `poll`/`try_recv` for the UI thread; no dependency; easy to read and test | Callers never block (fail-fast `Busy`) | Thread per connection would not scale to hundreds of peers (not a requirement) |
| B. tokio | Similar throughput; reactor wake-ups instead of thread wake-ups; extra runtime threads | Async API forces a runtime on callers; two executors next to GPUI's; heavier compile | Same | Dependency weight in a hot crate |
| C. mio event loop, one thread for all sessions | Fewest threads and context switches; same syscall pattern | ~2× the code (state machines for partial frames, timers, wake-ups); Windows readiness emulation quirks | Same | Harder to get the backpressure and auth deadline right |
| D. Run on the UI framework's executor | No extra threads | Couples ide-runtime to the UI crate | — | Violates T9 (UI-independent core) |

## Decision
Option A. One acceptor thread per listener authenticates connections sequentially; each
authenticated connection gets a reader thread (decodes, completes requests, batches incoming
items) and a writer thread (assigns sequence numbers, batches small frames into one `write`,
writes large ones directly). Callers use a synchronous, non-blocking-by-default API.

## Reasoning
Performance: at this scale a thread per direction costs nothing measurable, the round-trip
overhead is the two thread hops (~5 µs), and batching already brings event delivery within
2.25× of the raw socket floor. An event loop would save threads, not time. Developer
experience: no async colouring, no runtime dependency, the same style as ide-proc; tests and
benches are plain threads. UI polish: no call blocks the UI thread; `Busy` and `poll` let the
UI degrade gracefully. Accepted tradeoff: sequential authentication means a local process
that connects and stays silent delays the legitimate child by up to the authentication
deadline (5 s); only local processes can do that, and they could do worse.

## Consequences
- `Listener`, `Connection`, `Requester` and `Pending` are synchronous (`crates/ide-runtime/src/channel/host.rs`).
- If an IDE ever needs many simultaneous channels (e.g. tracing many nodes), revisit with
  option C; the frame codec (`FrameReader`, `encode_frame`) is I/O-model independent.

## How to overrule
Replace `host.rs`'s threads with an event loop or an async runtime; the codec, handshake and
wire format stay. Tests in `tests/host.rs` and `tests/memory.rs` describe the behaviour to keep.
