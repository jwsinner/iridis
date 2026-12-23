# 0760 — Held callers are released when their own reply is in their mailbox (matched by the call's monitor reference), not when the mailbox grows past a length read after the server resumed

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-14, under spec §13.0 · **Tickets:** DBG-14 · **Related:** ADRs 0607 (holding), 0603, 0761 · **Amends:** ADR 0607 ("Callers are resumed when their reply arrives")

## Context
`beam_elixir::beam_only_on_phoenix` failed with "held b got its reply" in about 1 run in
5 after main gained C-20 and F-03a (4 of 20 in DBG-13's runs, 0 of 20 before; main without
DBG-13 failed 2 of 4). The test pauses the cart in `handle_call` for b, holds b and c past
their 5 s timeout, resumes the cart, and waits 10 s for both results. b stayed `:pending`:
it was never resumed.

## Research
- **How a hold ended (ADR 0607).** On resume the agent (`iridis_dbg:resume/4`) sends
  `{resume, …}` to the guard and then `{resumed, Server}` to the watcher. On `{resumed}`
  the watcher switched the server's `receive` trace off, then read each held caller's
  `message_queue_len` as `base`, and resumed a caller once its queue grew past `base` (its
  reply), or after 30 s.
- **The race.** The guard resumes the server before the watcher handles `{resumed}`, and
  the server needs only to finish `handle_call` to reply. When b's reply landed before the
  watcher read b's queue, `base` already counted it. b is suspended and gets nothing else,
  so its queue never grew, and it stayed held until the 30 s cap. The test waits 10 s.
  The watcher's `trace:process/4` call on the server, made just before the read, works on
  the very process that is now running, which widens the window.
- **Measured.** With a temporary log line written right after the `base` read, 6 runs of
  `beam_only_on_phoenix` (load 7–10) showed a held caller's reply already in its mailbox in
  4 of the 6, microseconds after a `base` of 0. The order is decided by the schedulers;
  nothing orders the two messages the agent sends to two processes.
- **A deterministic reproduction** (a scratch module, OTP 29.2 with `+D`): suspend a
  gen_server, start the watcher, call the server from a caller, hold the caller, resume
  the server and let it reply, *then* send `{resumed, Server}`. With main's watcher the
  caller is still suspended 3 s later; with this ADR's it is released with its reply.
- **Why it began with the merges.** Neither C-20 nor F-03a changed `iridis_dbg_watch`,
  `iridis_dbg` or the guard; the race is DBG-07's own. C-20 changed the same VM's trace
  engine and loads more of the helper. The shift in timing was not traced to one line of
  either ticket. The fix removes the dependence on ordering, so it holds whatever the
  scheduling.
- **What the reply looks like** (`gen:do_call/4`, OTP 29.2 stdlib 8.1.3): with a timeout,
  `{[alias | Mref], Reply}`; with `infinity`, `{Mref, Reply}`; a dead server,
  `{'DOWN', Mref, process, _, Reason}`. `Mref` is the only reference live in the caller's
  `gen:do_call/4` frame (`erl_debugger:stack_frames/2` lists it among the timeout, the
  server and nils), and the `'$gen_call'` the server receives carries `{Caller, Tag}`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Match the reply by the call's monitor reference, taken when the caller is suspended** | One stack read per caller at hold time (the Callers view reads stacks already); a held caller's mailbox is read only when it grew | Correct under any ordering; an unrelated message does not release a caller early | — | Needs the reference: from the `'$gen_call'` trace, else the frame |
| B. Read `base` before the server resumes: the agent asks the watcher synchronously, then tells the guard | A round trip to the watcher on every resume, holds or not | Correct order, but any message still counts as the reply | — | The agent's resume path waits on the watcher |
| C. Take `base` when the caller is suspended (the server is paused, so no reply yet) | Free | Any message during a long pause releases the caller at resume, and it times out at once | — | — |
| D. Resume held callers as soon as the server resumes | Free | Their timer has fired: they exit with `timeout` before the reply | — | Defeats the hold |
| E. A longer wait in the test | — | Hides a 30 s hang from the user | — | Rejected by the ticket |

## Decision
**A.**
- `hold/4` suspends the caller and records `waits => #{Caller => #{ref, seen}}`. `ref` is
  the call's monitor reference: from the `'$gen_call'` tag when the call arrived while
  the hold was on (the receive trace), otherwise from the caller's `gen:do_call/4` frame.
  `seen` is the mailbox length at suspension.
- `replied/2` is the release test. The caller is released when its mailbox holds
  `{[alias | Ref], _}`, `{Ref, _}` or `{'DOWN', Ref, process, _, _}`. The mailbox is read
  only when it is longer than the last read. When the reference is unknown, any message
  that came after the suspension counts. Above 50,000 messages the caller is released.
- The test runs as soon as `{resumed}` arrives, then every 10 ms. Replies that came
  first release their callers at once. The 30 s cap, Release (hold off) and the
  watcher's exit still end every hold.

## Consequences
- The order of the guard's resume and the watcher's message no longer matters.
- A held caller that gets an unrelated message while it waits is not released before its
  reply. Before, it would have been resumed and timed out.
- A new gated test, `call_trace_beside_held_callers`, holds callers while two C-20 call
  traces run, stops one of the traces during the hold, and checks that both callers get
  their reply. b's traced `Cart.add/2` took 5.6 s, through the hold.
- `beam_only_on_phoenix` results under load are in `docs/progress.md` (DBG-14).

## How to overrule
To go back to the queue-length test, take `base` in `{resumed}` before the
`trace:process/4` call. That narrows the race but does not remove it. To remove it
another way, use option B.
