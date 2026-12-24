# 1242 — One settings-writer thread waits on `settings.lock`; changes are queued in the order asked and never block

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch W, under spec §13.0 · **Tickets:** hardening W (findings 3 and 4; review of batch S) · **Amends:** ADRs 1188, 1201

## Context
Every read-modify-write of `settings.txt` and `keymap.txt` takes the cross-process lock
`settings.lock` (ADR 1188), which another Iridis may hold. ADR 1201 moved Open Settings
File off the UI thread onto the background executor, as every palette toggle already was
(`cx.background_executor().spawn(Settings::update(..))`). Two problems remained:

1. **Parked executor threads.** A blocking `flock` on the background executor holds one of
   its threads (gpui starts one per core, `available_parallelism`) for as long as the
   other holder keeps the lock: another Iridis stopped in a debugger or by SIGSTOP, a hung
   network home folder. Each Open Settings click and each toggle or zoom step parks one more.
   After about as many as the machine has cores, every disk check, index, git and save task
   waits behind them.
2. **Unordered writes.** Two quick zoom steps (13→14, 14→15) were two tasks on different
   executor threads. Whichever reached the writer mutex first wrote first, so the file could
   keep 14 while the window showed 15. Under the lock, a dozen waiters are woken in any order.

The journey `reload-keeps-undo` step 8 now holds the lock, runs Open Settings File cores + 2
more times and 20 quick zoom steps, and then has another program change the open, clean
`money.ex`: the reload is background work. On main it never came ("not reached within 30 s",
with 18 clicks; and with no extra clicks, 20 zoom steps alone stopped it too).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One dedicated thread (`settings-writer`) runs every job that takes the lock, in the order queued; `Settings::update` queues and returns; changes waiting together are written in one read-modify-write; jobs that return a result (Open Settings File, the Neovim import) give it back on a channel the UI awaits; repeat Open Settings clicks while one waits are ignored with a notice** | No executor thread ever waits on the lock; queued zoom steps cost one write | Callers call `Settings::update` where the value changed (the UI thread); one place waits | Last value wins; "Waiting for another Iridis to finish with the settings" after 1 s | One thread for the process's life (idle on `recv`) |
| B. `try_lock` in a loop with a timeout on the executor | Threads still held for the timeout | — | Settings lost after the timeout | Order still lost |
| C. Keep the executor, add a sequence number and skip older writes | — | — | — | Threads still parked |

## Decision
**A.**
- `settings::writer()` starts the thread on first use; `write_loop` runs `Job::Run(f)` and
  `Job::Update(dir, f)`, coalescing the updates queued behind one for the same folder, and
  catches a panicking job (the writer goes on).
- `Settings::update(f)` (now `Send + 'static`) queues and never blocks; every caller calls it
  directly instead of through the background executor: zoom, theme, the editor toggles, Vim,
  format, Credo and stale-tests on save, completion keys, debug on launch, warm-up, What's New.
- `settings::in_order(f)` runs `f` on the writer after what was queued before it and returns an
  `async_channel::Receiver`. Open Settings File / Open Keymap File and the Neovim import's save
  use it. While one Open waits, a second click shows the waiting notice and does nothing; the
  notice also shows after 1 s of waiting.
- `with_lock` still blocks, now only on that thread.

## Tests
- Journey `reload-keeps-undo` step 8 (above). On main: failed, "background work stopped while
  Open Settings File and zoom waited for the settings lock: money.ex reloaded … not reached
  within 30 s". With the fix: the reload came while the lock was held, the file opened once it
  was free, and `settings.txt` holds the last of the 20 zoom steps.
- The order (finding 4) did not go wrong on main in the journey's one run (its 20 steps kept
  the last, 17 and 17, with the extra clicks taken out so the step could be reached). A model
  of main's pipeline built from the same parts (a FIFO pool of 16 worker threads, the writer
  mutex, `File::lock`, a read and an `fsync`ed write per step, 20 steps 2 ms apart; scratch
  program, not kept) kept a value other than the last in 200 of 200 rounds with the lock held
  first (step 5 each time) and in 8 of 200 without it (load 1–9). With the writer thread the
  order is the queue's, by construction.
- `ide-ui` `settings::tests::changes_wait_for_the_lock_on_one_thread_and_land_in_order`: with the
  lock held, 20 updates and an `in_order` job queue in well under 500 ms and nothing is written;
  once it is free the file holds step 20.

## How to overrule
Make `update_later` call `update_in` directly and wrap callers in the background executor
again: ADR 1201's behaviour.
