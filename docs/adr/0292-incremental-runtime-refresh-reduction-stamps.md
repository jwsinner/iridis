# 0292 — Incremental runtime refresh: reduction stamps as dirty bits

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-02

## Context
RT-02's refresh is manual (§8.8.2: "sampling is on demand"), but every A-12 refresh re-reads
everything: each supervisor's `which_children`, and every process's 11 `process_info` items.
On a dev VM with 10,000 workers that is the cost of the whole VM on every click, paid inside
the user's VM, even when nothing changed. tickets.md §7.7 records the founder's request to
stop re-checking everything when only a little changed — track what changed (dirty bits),
not re-diff the world. The question is what the dirty bit is, given that the helper must stay
read-only and cannot instrument the user's processes.

## Research
Measured on OTP 29 in a VM with 10,000 idle GenServer workers (scratch microbenchmarks,
`timer:tc` over 2,000 processes, i7-11850H, shared machine):

| Operation | Cost |
|---|---|
| `process_info(P, [reductions, message_queue_len])` | 0.11 µs per process (no bump) |
| cheap items (`registered_name`, `status`, `message_queue_len`, `reductions`, `initial_call`, `heap_size`, `trap_exit`) | 0.1–0.3 µs each, read from the process structure |
| "signal-path" items (`current_function`, `{dictionary, K}`, `memory`, `links`, `monitors`, `current_stacktrace`) | 1.5–2.4 µs each; each such call **adds exactly one reduction to the target** (the request is handled as a signal by the target) |
| full 11-item row × 2,000 | ≈ 8 ms |
| `erlang:processes()` (10,000) | 0.65 ms |
| `supervisor:which_children` (10,000 children) | 1.8 ms; `count_children` 2.6 µs |

- A process's reduction count only grows while it runs. If `{reductions,
  message_queue_len}` is unchanged, the process has not run and received nothing, so its
  current function, memory, links (except links made *to* it by others), dictionary and
  status are unchanged. That pair is a sound dirty bit for a row, readable at the cheap rate.
- A supervisor changes its children only while running (start, restart, terminate are
  handled in its loop; `EXIT` signals are messages because supervisors trap exits). So an
  unchanged reduction count means unchanged children: one cheap read instead of
  `which_children` + per-child reads.
- The observer effect: our own signal-path reads bump the target by one. A stamp taken
  before the full read would always look changed next time. Fix: re-read the stamp after
  the row (cheap). For a supervisor, its reply to `which_children` and garbage collection
  after a large reply are still in flight when the response is sent, so the stamp is read
  after the supervisor *settles*: a signal-path read as a barrier (it is processed after
  everything we sent earlier), then the cheap count; repeated until two consecutive
  barrier+read pairs differ by exactly the barrier's one reduction (≤ 8 rounds; in practice
  2). The `if_unchanged` check must run before anything that bumps the count (the
  `is_supervisor` dictionary read did, and made every check fail until it was moved).
- Alternatives considered: tracing (`erlang:trace` with `procs`/`running`) — invasive,
  global, one tracer per process, and the spec defers tracing (§8.8.5); `system_monitor` —
  not a change signal; polling diffs on the host — still reads everything in the VM;
  sequential tokens or `sys` statistics — need cooperation of the user's processes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Reduction stamps in the helper (per-stream ETS cache for rows; stamp round-trip for supervisors)** | Idle 2,000-row refresh reads 2 cheap items per process, sends only changes; unchanged supervisor is one cheap read | Host applies deltas to persistent models; protocol additions are optional params gated by a capability bit | Changed rows can be highlighted | Third-party `link/1` to an idle process is not seen until it runs; documented |
| B. Host-side diff of full answers | Saves nothing in the VM or on the wire | Simple | Same highlights | Still pays the 8 ms per refresh inside the user's VM |
| C. Tracing-based change feed | Push, not pull | Complex, global trace state | — | Conflicts with user tracing; heavy |
| D. Keep full refresh | — | Simplest | — | Cost grows with the VM |

## Decision
Option A, protocol additions under capability bit 3 (`docs/protocol/runtime-helper.md`,
"Incremental refresh"):

- `CHILDREN` answers carry `stamp` (settled reductions) and `pid`; a request with
  `if_unchanged => Stamp` gets `#{unchanged => true}` when it still matches. The host
  (`SupervisionTree::plan`) sends each expanded supervisor's last stamp.
- `PROCESSES` with `delta => #{stream, base}`: up to 16 streams per connection; the helper
  keeps `{Base, #{Pid => {Reds, QLen}}}` per stream in a public ETS table owned by the
  connection process (deleted on detach/close); rows whose stamp matches are skipped,
  changed and new rows are read in full and re-stamped after the read, gone PIDs listed.
  The answer names its `from` and new `base`; the host (`ProcessTable::apply`) accepts it
  only if `from` is the base it holds, else resets and asks again in full.
- Rows cut by the response budget are not recorded (so they are sent next time); a full
  answer is sent whenever the base is unknown.

## Reasoning
1. **Performance.** With 10,000 workers (release host, gated test, docs/perf/e-runtime.md):
   tree refresh p50 2.4–2.8 ms → 0.22–0.25 ms; 2,000-row process refresh p50 6.1–8.7 ms →
   1.5–1.6 ms with ~1 row on the wire; the helper's own microbench: an unchanged 10k-child
   supervisor 1.3 µs instead of 1,170 µs, a steady 2,000-row delta 1.1 ms instead of 7.2 ms,
   896 B instead of ~324 KB. The cost left is `erlang:processes()` and the stamp map, both
   proportional to what exists but at 0.1 µs/process instead of ~4 µs.
2. **Developer experience.** The models persist across refreshes, which E-02 needs anyway
   for restart detection (ADR 0293); the incremental path is the default and falls back to
   full answers by itself (no capability, lost base, raced request).
3. **UI polish.** `changed`/`first_seen` refresh numbers per row and node let the GUI
   highlight what changed since the last click.

## Consequences
- Known blind spots, documented in the protocol: a link or monitor created *by another
  process* towards an idle process, and a registered name given by another process, show
  up when that process next runs; a full refresh (new table) shows them at once.
- Another stream or tool reading the same processes with signal-path items makes those rows
  travel once more (each such read bumps the target by one reduction) — measured: after 15
  full reads by another request, the next delta resent all 2,000 rows, then dropped to ~1.
- The ETS cache costs ~54 bytes per stamped row (109 KB for one 2,000-row stream).
