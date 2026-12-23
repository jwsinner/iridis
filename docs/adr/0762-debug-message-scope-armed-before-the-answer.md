# 0762 — A message-scoped breakpoint is answered only once its targets are traced (the agent waits for the watcher, at most 5 s)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-14, under spec §13.0 · **Tickets:** DBG-14 · **Related:** ADRs 0601 (message scopes), 0607, 0760

## Context
`beam_only_on_phoenix` had a second failure besides the held callers: "the Agent handling
`{:get, _}`: timed out; paused 0". DBG-13 saw it once in 20 runs. This branch saw it in the
first full-suite run, at load 51, after the held-caller fix (ADR 0760) had passed in that
same run. The test sets a breakpoint scoped to the Store Agent handling `{:get, _}`, waits
for it to show as verified, and calls `Store.get/1`. The Agent never stopped.

## Research
- **The path (ADR 0601).** After a breakpoint request, the agent sends the scope targets
  to the watcher (`{targets, Ts}`, fire and forget) and answers the request. The watcher
  then sets `call` tracing on each target and patterns on its callback module's
  `handle_call/3`, `handle_cast/2` and `handle_info/2`. At a hit, the agent asks the
  watcher which message the process is handling (`handling/1`, 250 ms bound). With no
  answer, the hit is out of scope and the process runs on.
- **Measured** with temporary timings in the watcher. The beam test ran under synthetic
  CPU load: 40 busy loops on the 16-thread machine, load 62–79.
  - Arming the Cart target took 398 ms, arming the Store 398 ms, and clearing 185 ms.
    Setting a trace pattern waits for every scheduler to pass a safe point, and under
    that load the VM's threads wait for the CPU.
  - The failing run: the Store hit came while the watcher was still arming. Its
    `handling/1` request queued behind that work and timed out after 281 ms. The hit was
    let go, and nothing stopped.
  - Once armed, `handling/1` answered in 13–19 ms at the same load.
- **The bug.** The answer ("verified") went out before the scope was in force, so a
  message right after it was not seen. This is the same ordering fault as ADR 0760: one
  process acts on a fact that another has not finished establishing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The agent waits for the watcher's ack before answering a breakpoint request (at most 5 s)** | A breakpoint request takes as long as arming (µs when nothing changes; 0.4 s at load 79); hits queue meanwhile, then are decided with the scope armed | "Verified" means in force | — | The agent is busy for that time |
| B. The watcher answers the host itself after arming | The agent never waits | Same guarantee | — | Reorders the answer against the agent's other events; a second reply path |
| C. A longer `handling/1` bound (1 s) | Every hit during arming waits longer | Hides the order fault; still fails above the bound | — | Rejected by the ticket (no longer timeouts) |
| D. Read the handled message from the paused process's stack instead of a trace | No tracing at all | Depends on which frames keep the message live (gen_server keeps it for error reports, but not in every OTP release) | — | A redesign of ADR 0601 |

## Decision
**A.** `iridis_dbg_watch:targets/1` sends the targets and waits for
`{iridis_dbg_targets, Ref}`, monitoring the watcher. It gives up after 5 s
(`TARGETS_MS`) and then answers anyway, as before. `iridis_dbg_beam:after_request/2`
calls it for set, clear and pending breakpoint requests, before the agent replies. The
watcher never calls the agent, so the wait cannot deadlock.

## Consequences
- A breakpoint that the UI shows as set stops the next matching message.
- Under heavy load, setting or clearing a breakpoint takes up to the arming time
  (0.4 s measured at load 79). Hits that arrive meanwhile are decided after it.
- The `handling/1` bound (250 ms) is unchanged. A hit during a later tick's re-arm, after
  a module reload, can still miss under extreme load. That is recorded here; it was not
  seen in this ticket's runs.

## How to overrule
Restore the asynchronous `W ! {targets, Ts}` in `after_request/2` (and the watcher's
two-element clause). Option B is the alternative that keeps the agent from waiting.
