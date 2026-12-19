# 0524 — Frames and previews: read in a short-lived reader, raw first, rendered under a deadline, masked

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-05

## Context
A stop event carries the frames and the top frame's Elixir-named variables with `inspect`
previews (ADR 0493). `Kernel.inspect/2` runs user `Inspect` implementations: they may be
slow, raise, or call the paused process itself (which never answers). Running them in the
agent would stall every other stop and request. Previews must also not leak secrets
(ADR 0103).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A reader process per stop: suspend, copy the stack (512 words a slot), release, send the raw frames to the agent, then render and send again; the agent kills a reader after 300 ms of rendering and renders the raw frames with `io_lib`** | One spawn per stop (µs); the agent never blocks | A hanging `Inspect` costs 300 ms and a plainer preview, never the stop | Elixir previews almost always | Raw values are copied twice |
| B. Render in the agent | Lowest overhead | One bad `Inspect` stalls all debugging | — | Hang |
| C. Ship values unrendered | — | The IDE has no Elixir formatter | Erlang syntax | — |

## Decision
**A.** `iridis_dbg_vars`:
- The paused process is suspended only while its stack is copied. Top-frame values above
  512 words are read again with a 64 Ki-word preview bound (`peek_stack_frame_slot/4`).
  Suspensions die with the reader.
- Previews: `inspect(limit: 20, printable_limit: 120)`, cut to 480 bytes on a UTF-8
  boundary. Values above the preview bound show as `<large term, N words>`; DBG-05 fetches
  them lazily.
- Masking: values of variables with secret names, and of secret map, struct and keyword
  keys (depth 6, 4,000 nodes), are replaced by `"*****"` before `inspect`. The predicate is
  the owner's (`iridis_helper_term:is_secret/1` through the channel adapter), else a small
  built-in list (ADR 0526).
- Names follow ADR 0492; at most 64 frames and 64 variables a frame are sent.
- A crash while naming costs the variables, never the stop. A crashed or killed reader
  makes the agent report the stop from what it has.

## Consequences
- FRAMES (another frame's variables) uses the same reader, answered to the request's
  worker directly.
- DBG-05's evaluation in frame follows the same rule: never in the paused process, never
  in the agent.
