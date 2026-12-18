# 0062 — Framed channel: backpressure, delivery and reconnect invalidation

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11a, under spec §13.0 (lead agent reviews) · **Tickets:** A-11a (used by A-11, A-12)

## Context
A-11a acceptance: "a slow consumer applies backpressure without unbounded memory growth".
Spec §8.5 also requires explicit truncated/dropped markers, request timeouts and cancellation,
and that a reconnect invalidates stale handles; §8.8.2 says exceeding a limit is visible,
never silent; §8.8.4 says reconnection increments the generation. The two users differ: lost
ExUnit events mean wrong test results, while runtime-helper events are rare and its traffic
is mostly request/response.

## Research
- TCP flow control: when the host stops reading, the child's socket send buffer fills and
  `gen_tcp:send` blocks (or times out with `{send_timeout, T}`); nothing is lost.
- Measured on the reference machine (`docs/perf/a-11a-channel.md`): handing items to the
  consumer one by one through std's bounded channel cost 222 ns/event, dominated by waker
  registration and shared-counter cache traffic; one hand-over per socket read (≤ 256 items)
  cut it to 142 ns; recycling buffers in stacks of 16 and releasing queue charge every 32
  items (or when a batch is drained) cut it to 72 ns (2.25× the raw socket floor).
- Memory test (`tests/memory.rs`, all-thread live-heap tracking): a child flooding 64 MiB at a
  consumer that does not read raises peak heap by 1.27 MB with a 1 MiB queue bound, under
  both policies.

## Alternatives

### D1. Policy when the host's incoming queue is full

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Block (default): stop reading; TCP pushes back to the child** | No work wasted; bounded memory | Lossless; child decides how to cope (block or drop + DROPPED) | Test results never silently missing | Responses queued behind events wait (head-of-line) |
| **DropNewest (per-session option): keep reading, discard events, deliver one DROPPED marker with the exact count; BUSY for requests** | Host never stalls; bounded memory | Lossy but explicit | Fresh data keeps flowing | Consumer must handle markers |
| Unbounded queue | — | Simple | — | Violates the acceptance criterion |
| DropOldest | Needs eviction bookkeeping | Lossy | Keeps latest | Loses the start of a run (suite/module events) |

### D2. What the bounds count
**Items and bytes**, bytes as payload *capacity* plus 64 bytes per item (the honest memory
cost), one item larger than the byte bound admitted into an empty queue. Defaults: 1024 items,
4 MiB. Counting only items would allow 1024 × 2 MiB; counting only bytes would allow huge
numbers of empty items.

### D3. Hand-over to the consumer

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Batches: one channel operation per socket read (≤ 256 items), buffers recycled in stacks, queue charge released lazily (every 32 items or when a batch is drained)** | 72 ns/event (2.25× floor) | Same `recv` API; batching invisible | Latency unchanged: the batch is handed over before any read that could block | Consumer-side state needs a `RefCell` (Connection is used from one thread anyway) |
| Per-item channel send | 222 ns/event (7×) | Simplest | — | — |
| Lock-free SPSC byte ring with borrowed views | Lowest | `unsafe`, lifetimes leak into the API | — | Complexity |

### D4. Host sends
Bounded outgoing queue (default 256 frames); a full queue fails the call with `Busy`
immediately. Blocking with a timeout would stall a UI thread; unbounded would break the bound
when the child stops reading.

### D5. Requests, responses and timeouts
Responses bypass the event queue and go straight to the waiting `Pending` (never dropped).
Memory for unconsumed responses is bounded by `max_in_flight` (default 16) × `max_payload`
(default 2 MiB) = 32 MiB worst case. On timeout the host sends CANCEL; the request's slot is
freed only by the child's answer (the child must answer every request exactly once), so a
child that never answers makes the host return `Busy`, never grow. Dropping a `Pending`
cancels it.

### D6. Reconnect and stale handles

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Session-wide generation counter; every handle (`Requester`, `Pending`, `Connection`) remembers its generation and fails with `Stale` once a newer connection authenticated; the old socket is shut down and its outstanding requests fail `Stale`; single-use reconnect token from WELCOME** | One atomic load per call | Mistakes surface as a typed error, not as replies from the wrong VM state | RT-04's "connection generation" comes for free | — |
| Generation stamped on every frame and checked by the peer | 4 more bytes per frame | Same safety; redundant with one connection per socket | — | — |
| No reconnect (child restarts the VM) | — | Simplest | Loses the user's running app | Unacceptable for a dev VM |

## Decision
As marked in bold: `Overflow::Block` by default, `Overflow::DropNewest` available per session;
item and byte bounds; batched hand-over; fail-fast host sends; responses outside the queue;
generation-based invalidation with rotating single-use reconnect tokens.

## Reasoning
Performance: blocking costs nothing and pushes the problem to where it can be solved (the
child bounds or batches); batching brought per-event host cost from 7× to 2.25× of the floor.
Developer experience: the default is lossless, every loss is counted and delivered as a
marker, and stale use is a typed error. UI polish: no call blocks the UI, markers make
drops visible. Accepted: in Block mode a stalled event consumer also delays responses;
callers see request timeouts, and a consumer that cannot keep up should use DropNewest.

## Consequences
- A-11 (ExUnit) should use Block and a formatter that blocks on a full socket (slowing the run
  is better than losing results). A-12 (helper) may use either; its events are rare.
- `ConnectionStats` exposes queued bytes, peak, drops and block counts for diagnostics.

## How to overrule
Change `ChannelConfig::default()` (policy, bounds) or the batching constants in `host.rs`;
`tests/memory.rs` and `tests/host.rs` assert the bounded-memory and marker behaviour that must
survive any change.

## Revisions
- **Revision 1 (2026-12-18, lead-agent decision, applied in A-12).** A read that fails with
  `ConnectionReset` or `ConnectionAborted` on an authenticated connection is reported as
  `CloseReason::PeerClosed`, not `CloseReason::Io`: a child that exits with unread data in
  its socket (a crashed or killed VM) makes its OS send RST, and that means the peer went
  away. The raw `io::ErrorKind` is kept for diagnostics in
  `ConnectionStats::peer_close_error` (a field rather than a variant payload, so existing
  `PeerClosed` matches stay valid). Other I/O errors stay `Io`. The test is split into an
  orderly close and a deterministic unread-data close (`tests/host.rs`), which previously
  failed intermittently on CI.
