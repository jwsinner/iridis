# 0521 — A guard process is the registered `erl_debugger` and the only holder of resume funs

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-04, DBG-07

## Context
In OTP 29 a process that hits an enabled line sends `{debugger_event, Session,
{breakpoint, Pid, MFA, Line, Resume}}` to the registered debugger and then waits, with no
timeout, for a reference only `Resume()` sends (`erts_internal:breakpoint/4`). If the
process holding the funs dies, the paused processes wait forever. If a fun is called twice,
the second message lands in a user process's mailbox (a GenServer would log an unexpected
message). The spike's agent held the funs itself, next to the compiler, the stack reader and
the socket.

## Alternatives

**A. A tiny guard process (`iridis_dbg_guard`) registered as the debugger. It records each
`Resume` before forwarding the hit to the agent, is the only process that calls a `Resume`,
and resumes everything when the agent goes away.**
- **Performance:** one extra message per hit and per resume (a few µs; the hit → decoded
  latency in the gated test is 0.3–3 ms, mostly the stack read and previews).
- **Developer experience:** paused processes survive any agent failure: a bug, a `kill`,
  a lost IDE. Exactly-once resume.
- **Other risks:** the guard itself must not fail. It calls only BIFs and the resume funs
  (which are `Pid ! Ref`), runs no user code, compiles nothing, and cannot hit a breakpoint.

**B. Resume funs in an ETS table with the guard as `heir`.** Survives the owner's death the
same way, but hits already sitting in a dead agent's mailbox are lost with it. Rejected.

**C. Funs in the agent (spike).** Any agent failure leaves processes paused. Rejected.

## Decision
**A.** On the agent's `DOWN` (or a `stop` from it at detach) the guard calls every held
`Resume`, unregisters, then drains its mailbox for 200 ms of quiet, resuming hits that were
sent just before the slot was freed. Hits by the agent itself are resumed at once (it must
never wait on itself). The agent asks for resumes with `{resume, Agent, Pid}` and tells the
guard to forget a process that died while paused.

## Consequences
- DBG-04's steps resume through the guard too; nothing else may call a `Resume`.
- The guard's `DOWN` makes the agent detach: without it nothing can be resumed.
