# 1366 — The budget's exit and Ctrl+C pressed again never wait for the logger's lock

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 3) · **Amends:** ADRs 1300 (decision 4), 1330 · **Related:** ADR 1365

## Context
Batch AF (ADR 1330) replaced signal-hook's conditional shutdown, which exits from the
signal handler without any lock, with two exits of Iridis's own threads: the budget's and
Ctrl+C pressed again. Both called `log::warn!` and then `log::logger().flush()` before
`_exit`. The logger takes a lock for every line: the release log file's `Mutex<File>`, or in
a debug build `std::io::stderr`'s lock. A thread stuck in a log write holds it: a debug
build piped into a pager that is paused (`iridis 2>&1 | less`, the pipe full), a log on a
stuck disk. Then both ways out waited behind it, and only `SIGKILL` ended Iridis. The
signal thread also logged "already ending" itself, so a stuck log write kept it from ever
reading Ctrl+C pressed again.

Verified: `system_end::unix::tests::the_budget_exits_while_a_log_write_is_stuck` (a child
process holds stderr's lock on a thread, arms a 100 ms budget, and must exit with the armed
code) on main's way out (`log::warn!`, `logger().flush()`, `_exit`): "the budget did not
exit in 10 s while a log write was stuck". **Verdict: confirmed** (plausible in the review;
reproduced here).

## Decision
1. **The last word goes on a thread of its own, for at most 200 ms**, then `_exit`
   (`system_end::give_up`, used by the budget and by Ctrl+C pressed again). The write itself
   may block (a full pipe, a stuck disk); the exit does not wait for it.
2. **That write takes no lock it would wait for** (`logging::write_now`): the log file only
   through `try_lock` (skipped if a writer holds it); with no log file (debug builds), the
   bytes go straight to file descriptor 2 with `write(2)` on Unix, past `std::io::stderr`'s
   lock.
3. **The signal thread never logs.** Its notes ("SIGHUP 5 ms after the first signal: already
   ending") go through a channel to a thread of their own, which may block in the logger
   without keeping Ctrl+C pressed again from being read.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A bounded last word on its own thread, lock-free paths, a notes thread (chosen)** | Two idle threads; nothing on the edit path | Both ways out always exit; the reason is still logged when it can be | — | The last word may be missing from a log that was stuck anyway |
| B. `_exit` with no message | — | No word in the log of why Iridis ended | — | Harder to diagnose a hung end |
| C. signal-hook's conditional shutdown again | — | — | — | Brings back ADR 1330's bug: a closed terminal's second `SIGHUP` ends Iridis before the keep |
| D. `poll` stderr for room, then write on the exiting thread | — | — | — | A regular file on a stuck mount always polls ready, then the write blocks |

## Tests
- `system_end::unix::tests::the_budget_exits_while_a_log_write_is_stuck` (main's way out:
  not exited after 10 s; now exits with the armed code at once).
- Crash cases `sigterm-hung-keep`, `display-gone-hung-save` and `sigint-again-mid-end` read
  the last word ("system end: still running 4.0 s after SIGTERM: exiting now", "system end:
  SIGINT again: exiting now") from the log.
