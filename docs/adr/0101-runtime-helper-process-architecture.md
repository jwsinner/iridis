# 0101 — Runtime helper: one connection process, one worker per request; host session API

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12 (input to RT-01..RT-04)

## Context
The helper runs inside the user's development VM (spec §8.8.1). It must never stop or slow
the application, serve requests that may block (a `sys:get_state` on a busy GenServer waits
up to 2 s; `which_children` on a large supervisor), support CANCEL and DETACH from the
framed channel (ADRs 0061, 0062), forward node up/down events in order with node list
snapshots (spec §8.8.4), and leave nothing behind after detach. On the host, the GUI needs a
typed, non-blocking API over the channel (`ide_runtime::channel`, ADR 0060).

## Research
- `sys:get_state/2` with a timeout leaves a late reply in the caller's mailbox if the target
  answers after the timeout (it uses a plain `gen:call`); a long-lived caller would collect
  them. A worker process that is killed on timeout drops them with its mailbox.
- `gen_server:call(Sup, which_children)` to a process that is not a supervisor crashes that
  process (unknown call). Detecting the behaviour without contacting the process:
  `'$initial_call'` in the process dictionary is `{supervisor, Mod, 1}` for every
  supervisor flavour (Erlang `supervisor`, Elixir `Supervisor`, `DynamicSupervisor`,
  `PartitionSupervisor`, `Task.Supervisor`, `Registry`), and `current_function` is
  `{gen_server, loop, _}` / `{gen_statem, loop_receive, _}` / `{gen_event, fetch_msg, _}` for
  an idle server (verified on OTP 27 and 29).
- `net_kernel:monitor_nodes(true, [{node_type, all}, nodedown_reason])` delivers
  `nodeup`/`nodedown` to the subscribing process; on an unnamed VM it succeeds and simply
  delivers nothing (does not start distribution; checked by the `node_list_unnamed_vm…`
  test).
- `gen_tcp:send/2` blocks when the host stops reading; `{send_timeout, 10000},
  {send_timeout_close, true}` bounds that.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Registered connection process owning the socket and node subscription; each request in an unlinked, monitored worker that bounds and encodes its answer and exits with it; deadline timer, CANCEL and DETACH kill workers** | Requests run concurrently (a slow state call does not block a process refresh); encoding happens in the worker, the connection process only frames | Simple failure model: a worker crash is one ERROR reply, never a helper crash; late replies die with the worker | Cancel and timeouts are immediate in the UI | One spawn per request (~5 µs) |
| Everything in the connection process | No spawn | A 2 s state call blocks every other request; late replies accumulate in the mailbox | UI stalls behind one slow process | Blocking `sys` calls inside the socket owner |
| A pool of workers | Same as per-request | Pool lifecycle, stuck workers still need killing | — | More code for no measured gain |

Host side:

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **`RuntimeListener` → `RuntimeSession` (owns the connection, node table, close reason) + cloneable `RuntimeClient` handing out `PendingReply<T>` (`wait`/`poll`/`cancel`, drop cancels)** | Decoding happens on the caller's thread when the reply is taken; no extra thread | GUI polls in its frame loop or waits on a background executor; typed results and `RuntimeError` | Cancelling by dropping fits view lifetimes | — |
| A callback/async API | — | Needs an executor; ide-runtime has none (ADR 0060) | — | — |

## Decision
- Helper: `iridis_helper` (connection), `iridis_helper_ops` (operations),
  `iridis_helper_term` (bounding, masking). The node list snapshot (`NODES`) is answered
  inline by the connection process so its RESPONSE is ordered with the node events it sent;
  every other method runs in a worker. A worker's deadline is its request timeout + 1 s;
  on expiry the connection process kills it and replies `TIMEOUT`. Crash reasons are never
  echoed to the host (they may contain state); the reply says the operation failed.
- DETACH: kill workers, `net_kernel:monitor_nodes(false, …)`, reply DETACH, close. The
  helper process then exits; nothing stays registered.
- Host: `RuntimeListener::bind` (loopback, one-time token), `instrument(spec, dist)` to
  launch, `accept(timeout)` (connect + `INFO`), `RuntimeSession::{poll_events, nodes,
  detach, ended}`, `RuntimeClient::{info, applications, children, processes, state}`.
  A crashed VM ends the connection with `CloseReason::PeerClosed`; pending replies fail
  with `RuntimeError::TargetDown`.
- `NodeTable` reconciles events and snapshots: events whose sequence number precedes the
  snapshot response are applied first, then the snapshot, then later events; a peer that
  reconnects gets a new generation; duplicates are ignored.

## Reasoning
Performance first: concurrency between slow and fast requests, and no unbounded mailbox in
the user's VM. Developer experience: one failure path (worker exit) for every operation, a
typed host API without an executor. UI polish: cancellation and timeouts are prompt.

## Consequences
RT-01..RT-04 build on `RuntimeSession`/`RuntimeClient`. Protocol details:
`docs/protocol/runtime-helper.md`.

## How to overrule
Moving work into the connection process is local to `iridis_helper.erl`; the wire protocol
does not change.
