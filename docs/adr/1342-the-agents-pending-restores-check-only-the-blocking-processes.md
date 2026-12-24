# 1342 — The debug agent's pending restores check only the processes in the way

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AG, under spec §13.0 · **Tickets:** hardening AG (review of batch AD, finding 3) · **Amends:** ADRs 0520, 1310

## Context
A restore that a process blocks (it still runs the module's original code) is pending.
ADR 1310 gave the restorer a cheap rule: once a second it asks only the processes that
blocked the last try (`erlang:check_process_code/2`, each one's own stack), and runs the
full restore, whose `code:soft_purge/1` checks every process, when they are clear or every
30 s. The agent's own tick did not: for each pending restore it called the full restore,
a soft purge and then `old_code_pids/1` (a scan of every process), every second. Before
ADR 1310 such a restore ended after 30 s. Since ADR 1310 the next agent takes the
restorer's modules over, and their restore is pending for as long as the loop that holds
them lives, so that cost went on for the whole session.

## Research
Measured in the rules lab (OTP 29.2, `+D`, 100,000 idle processes, three modules taken over
from the restorer, each held by a `receive` loop; load 5):

| | soft purges by the agent in 3 s | VM CPU time in 10 s |
|---|---|---|
| main | 8, 6 (two runs) | 11,289 ms, 12,640 ms |
| this ADR | 0 | 32 ms |

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The tick uses the restorer's rule for every pending restore (chosen)** | ≤ 16 stack checks a second per module; a full try every 30 s (5 s with no known process) | The disk code is back within a second of the loop ending | — | A module whose old code a new process enters (none known) waits ≤ 30 s |
| B. Leave the taken-over modules to the restorer | Same | A breakpoint set there again needs the agent to own it | — | Two owners of one module |
| C. Slow the tick down for pending restores | Still a full scan per try | Slower restore | — | — |

## Decision
**A.** `restore_wait/4` is shared by the restorer and the tick. A pending restore records
`tried` (monotonic ms) at each full try, and at the takeover. The tick tries it when the
processes that blocked it are clear, when 30 s (5 s with none known) have passed, or at
once when someone else reloaded the module (the restore then only forgets it). The linger
restore of step modules and a cleared breakpoint still try at once.

## Tests
- Gated `ide-runtime/tests/debug_rules_elixir.rs::adopted_modules_are_not_purged_every_second`:
  the setup above, the agent's calls to `code:soft_purge/1` counted with a trace session
  for 3 s; then the loops end and the disk code is back. **Main:** 8 soft purges.
- `a_module_left_instrumented_at_detach_is_taken_over_and_restored` (ADR 1310) still
  restores within 0.2–1.1 s of the loop ending.

## Consequences
None visible; less CPU while a module stays taken over.

## How to overrule
Make `restore_due/3` return `true`.
