# 0520 — Debug agent: started on the first DEBUG request, one agent and one guard per node, requests in arrival order, detach on owner loss

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-03, DBG-09, DBG-11

## Context
ADR 0491 puts our own agent on `erl_debugger` in `helper/`. DBG-02 makes the spike's agent
production-grade. The founder's bar for this ticket: never leave a process paused without
an IDE, never purge running code, never crash the user's VM. The node has a single
`erl_debugger` slot, and a paused process waits in `erts_internal:breakpoint/4` for a
message only its `Resume` fun can send (read from the OTP 29.2 source).

## Alternatives

**A. One long-lived agent process (`iridis_dbg`, registered) plus a guard (ADR 0521), both
started by the owner on its first DEBUG request; the agent monitors the owner; requests are
messages in one mailbox; readers do the risky work (ADR 0524).**
- **Performance:** nothing runs and nothing is registered until the user debugs (zero idle
  cost beyond `+D`). One mailbox hop per request.
- **Developer experience:** set and clear never reorder (they are sent by the connection
  process, in the IDE's order, to one mailbox); a lost IDE always ends the session.
- **UI polish:** every state change is one event.
- **Other risks:** the agent is a single point of failure, which the guard covers.

**B. Start the agent at helper boot.** Holds the node's debugger slot whether or not the
user debugs, so another tool (edb, a user's own) can never register. Rejected.

**C. Handle each request in the helper's per-request worker, with state in ETS.** Workers
run concurrently, so a SET followed by a CLEAR may apply in the other order; breakpoint
state, pending loads and paused processes need one owner. Rejected.

## Decision
**A.**
- The connection process calls `iridis_dbg_channel:submit/4` for a DEBUG method. That
  calls `iridis_dbg:start/2` if no agent runs (spawn, guard registration, `register` – a
  few hundred µs), then sends the request. The answer goes to a worker of the helper's usual
  kind, so deadlines, CANCEL and the in-flight limit apply unchanged.
- The agent monitors its owner (the connection process). On `detach` and on the owner's
  `DOWN` (DETACH, a closed socket, a crashed IDE) it disables every enabled line, has the
  guard resume every paused process and free the slot, loads back the disk code of every
  module it instrumented, and exits. Modules whose old code is still running at that
  moment are retried by a small restorer for 30 s (never purged).
- Every message is handled under `try`. A failure costs that message: a hit is resumed, a
  request gets an `internal` error.
- The agent never runs user code: frames are read and previews rendered by short-lived
  reader processes (ADR 0524). Hits by readers are resumed at once.
- The agent uses `message_queue_data = off_heap` so a burst of hits does not grow its heap.

## Consequences
- DBG-03's `DebugSession` sees a debugger that exists from its first request until detach.
- DBG-09 (debug the running app) only needs `+D` at launch; attaching is the first request.
- DBG-11 starts the same engine on another node through that node's helper.
