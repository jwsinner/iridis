# 1240 — One disk check or reread per tab in flight; a check asked for meanwhile runs when it lands

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch W, under spec §13.0 · **Tickets:** hardening W (finding 1; review of batch S) · **Amends:** ADR 1204 · **Related:** ADRs 0143, 1110, 1187

## Context
Every watcher batch that touches an open file starts a disk check off the UI thread
(`check_disk`): it hashes the file and, for a clean buffer, reads it and plans the reload
(`reload::reread`). Nothing kept two of them from running at once. ADR 1204 then made a read
that finds the buffer moved on (and the file not the one the document last saw) read again
instead of finishing. Under a file another program keeps rewriting while it is open and
clean (`log/dev.log` during `phx.server`, a generated file in a watch loop), whose read and
plan take longer than the watcher's batches come (at most every 300 ms while events keep
coming, ADR 0142), each landing reload moves the version, every other read in flight is then
stale and reads again, and new batches keep adding reads. Each holds the file's bytes, a
copy of the buffer and a plan, and a background-executor thread while it runs.

Measured with the new `reload-keeps-undo` step 10 (a 2,000-line file rewritten every 10 ms
for 5 s, each reread made 400 ms slower as a multi-megabyte file's read and plan are): on
main **53** checks and rereads started, **6** in flight at once (7 over the journey).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Per tab, at most one check or reread in flight; a check asked for meanwhile is remembered and runs (once) after it lands; each read is numbered and a result older than the newest started is dropped** | Reads bounded at one per tab, whatever the rewrite rate; 13 started in the same 5 s | One small struct on the tab; the landing paths gain one gate | The buffer still follows the file (every landing that is current is applied), and ends as the file | A read that hangs (a dead network mount) would hold the next check back: after 60 s a new one may start, the old result dropped |
| B. Numbered reads only (drop older results), no limit in flight | Fewer applies, but as many reads in flight as batches during one read | Simple | Same | Memory and executor use still grow with the read time |
| C. After one retry, show the changed-on-disk banner instead of reading again | Bounded | — | A question for a clean buffer the user never touched | Does not bound the checks the batches start, only the retries |
| D. Debounce checks per tab by time | Bounded by the interval | A timer per tab | Reload lags by the interval even for one write | Still unbounded when a read is slower than the interval |

## Decision
**A.** `Tab::disk_read` (`DiskRead { newest, since, again }`):
- `check_disk` skips a tab with a read in flight (and not older than `DISK_READ_STUCK`, 60 s),
  setting `again`; otherwise it numbers the check.
- `reload` (the banner's Reload, Vim's `:e!`, a reread ADR 1204 asks for) always starts a
  read and numbers it, superseding a check in flight.
- A landing (`apply_disk_state`, `reload`'s) whose number is not the tab's newest is dropped
  (`disk_read_landed`); otherwise it is applied as before, then `disk_read_again` runs one
  check if `again` was set and no new read started, deferred to the end of the effect cycle
  (a reload's edit has reached the document by then).

ADR 1187 (typed text is never replaced) and ADR 1204 (no older read in a clean buffer) are
unchanged: the same `apply_reload` decides. With one read per tab, a reread loses its race
only when the user edits during it (typed: the banner; typed and saved: read once more), so
the retry loop of ADR 1204 is one read at a time.

The probe now reports `disk_reads { in_flight, peak, started }` (counted by a token held by
each check and reread task, `reload::InFlight`); a driver-only `IRIDIS_JOURNEY_SLOW_READ` file
makes rereads 400 ms slower while it exists.

## Tests
`reload-keeps-undo` step 10 (journey). On main: failed, "6 in flight at once" (53 started,
peak 7, resident memory 238,972 KiB before, at most 240,580 KiB during). With the fix: at most
1 in flight (peak 2 over the journey, from a user Reload superseding a check in step 7), 13
started, the buffer equal to the last rewrite and clean. Steps 7 and 9 (ADRs 1187, 1204) still
pass.

## How to overrule
Remove the gate in `check_disk` and the number checks in the landings: reads pile up again
under a file that keeps changing.
