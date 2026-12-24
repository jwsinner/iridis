# 1144 — Debugging named nodes, five runs in a row, and a node that dies while paused

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (IEX-12, ELS-04) · **Related:** ADRs 0490, 0607

## Context
- **IEX-12.** Other Elixir debuggers fail on cookies, epmd, `BIG_CREATION` and
  host names, because they attach over Erlang distribution. Iridis's debugger uses the
  helper's loopback TCP channel with a one-time token, with no distribution, so the class
  was marked Immune. Nothing tested a project started as a named node, though (`--sname`,
  a cookie, its own epmd). Pids of a named node carry the node name and a creation, which
  is where `BIG_CREATION` bit others.
- **ELS-04.** ElixirLS's debugger worked once, then failed silently on later attempts.
  Nothing tested repeated runs here.

## Decision
No code change: the tests below hold the behaviour, so the verdicts stand on evidence.
1. A named node debugs like an unnamed one. The engine needs no distribution, cookie or
   epmd.
2. A debug session belongs to one helper connection: `take_debug_lane` hands the lane out
   once. Debugging again starts a new run, as the IDE does. Five runs in a row each stop,
   and each VM leaves no process behind.
3. A node that dies while a process is paused makes the next request fail at once (12 to
   17 ms in the runs), not at the request timeout.
4. **Large Phoenix requests (ELS-04's memory class)** stay Immune by design. There is no
   `:int` interpretation; only modules with a breakpoint are recompiled. Callers of a
   paused GenServer can be held (ADR 0607).

## Tests
- `crates/ide-runtime/tests/debug_rules_elixir.rs::named_nodes_with_their_own_epmd_debug_five_times_in_a_row`
  (gated): five rounds, each with `--sname`, a scratch cookie and `ERL_EPMD_PORT` set to
  a free port. The host's epmd is never used, and the test's epmd is stopped at the end.
  Each round sets, stops and continues, then stops the VM with nothing left. In round 5 the
  VM is killed while paused, and the request fails in about 15 ms. Rounds took 0.4 to
  0.9 s (4.6 s for the first, under load).
- `crates/ide-debug/tests/session_elixir.rs::five_debug_runs_in_a_row_each_stop_on_phoenix`
  (gated): five Phoenix runs, each verified at `ProductController:7`, stopped, resumed
  (HTTP 200) and stopped with nothing left. Times were 9.4 s for the first (compiling)
  and 0.6 to 0.7 s for each run after it.

## Not done
- The call-history soak (200 Phoenix requests with history on, RSS bounded) is not run in
  this batch.
- Pausing a Phoenix request for longer than its client's timeout is not tested. The
  client gives up; the handler stays paused until it is resumed.
