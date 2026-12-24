# 0210 — Unix owned trees include `setsid` descendants: parent-PID ancestry, tracking, pidfds

**Status:** accepted (implementing agent; lead reviews); see ADR 1200: a dump after the IDE dies comes from its closed pipes, not this order  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the A-07 follow-up, under spec §13.0 · **Tickets:** A-07 (used by C-05, C-06, RT-01) · **Revises:** ADR 0011 D2 (Unix), ADR 0171 ("those processes stay not owned")

## Context
ADR 0011 defined an owned tree on Unix as the processes whose process group or session ID
equals the root's PID. C-05 (ADR 0171) found that the BEAM's `erl_child_setup` calls
`setsid()` for itself and for every port program, so Expert's engine node, Phoenix's
esbuild/tailwind watchers and every other port program run outside the tree's group and
session. C-05 fixed priority only. Stop and leak checks still missed them, although spec
§1.3 says "Port programs started by an owned VM (Phoenix esbuild/tailwind watchers, for
example) are owned". Three things needed deciding: the membership rule, how to identify
processes across time without PID-reuse races, and the order in which a stop asks them to
exit.

## Research
Measured on this machine (Linux 6.8, Ubuntu 24.04, 16 threads, no root; OTP 29.2,
Elixir 1.20.5; about 520 processes) unless marked otherwise.
- **The leak, reproduced with a real BEAM.** `erl -noshell` opening a port program (`sh`
  that traps TERM and HUP, then `exec sleep`) gives `beam.smp` (own group) →
  `erl_child_setup` (own session) → `sleep` (own session). After `kill -9` of the BEAM,
  `erl_child_setup` exits and the port program is re-parented to PID 1, in its own session.
  On the base code, `stop` of that node reported `Graceful` with `remaining: []` in 45 ms
  while the port program kept running (test `port_program_ignoring_eof_is_stopped_with_its_node`,
  run against the base commit).
- **The A-07 Phoenix acceptance test fails on the base code on Unix.** With esbuild and
  tailwind installed, `phoenix_server_with_watchers_leaves_no_owned_processes` timed out
  with "watchers not seen: [beam.smp]", because the watchers are port programs. It passes
  with this change (stop graceful in 31 ms, nothing left).
- **When ancestry is lost.** A port program descends from the tree only while its
  `erl_child_setup` lives. That process exits when the BEAM closes its socket, so by the
  time the BEAM has stopped, a port program that ignores EOF is an orphan of PID 1 (or of a
  subreaper such as `systemd --user`). Ancestry must be captured while it still holds.
- **`erl_child_setup` and signals, observed.** It ignores SIGTERM: it was still running 0.5 s
  after one. If it dies anyway (SIGKILL), the VM prints "erl_child_setup closed", writes
  `erl_crash.dump` into its working directory (the user's project) and aborts, without
  running `init:stop/0`. So a stop must not kill it while the VM still runs. Port programs
  that get SIGTERM while the VM is still shutting down die under it. A Phoenix app then
  logs watcher exits during its shutdown.
- **Daemons.** `epmd -daemon` and daemon(3) fork, `setsid` and fork again; the intermediate
  exits, so the daemon has no owned ancestor left (observed: `epmd` PPID 1). A process that
  `setsid`s but stays a child (`erl_child_setup`) keeps its parent.
- **PID reuse.** `pid_max` is 4,194,304 here. A process group or session ID is not reused
  while the group or session has members, but an individual tracked PID can be reused once
  its process exits. `/proc/<pid>/stat` field 22 (start time in clock ticks) and macOS
  `pbi_start_tvsec/usec` tell two processes with the same PID apart. `pidfd_open` (Linux
  5.3) and `pidfd_send_signal` (5.1) give a handle that never names another process.
- **cgroup v2** (Linux). This session runs in `session-N.scope`, owned by root, so not
  delegated; `systemd-run --user --scope -p Delegate=yes` creates a delegated one in
  5.8 ms p50 (3.7–16.7, 15 runs). Inside it, per tree: `mkdir` 15 µs, moving a PID into
  `cgroup.procs` 21 µs, `cgroup.kill` 11 µs, `rmdir` after exit 27 µs (p50 of 50). Moving
  a PID after `posix_spawn` races the child's first forks; spawning straight into the
  cgroup needs `clone3(CLONE_INTO_CGROUP)`, which std does not offer. Not every Linux has a
  systemd user manager (Alpine, Void, many containers and WSL setups), and macOS has nothing
  similar.
- **`PR_SET_CHILD_SUBREAPER` on the IDE.** Orphans would re-parent to the IDE instead of
  PID 1, but nothing says which tree they came from, daemons (`epmd`, `ssh-agent`,
  `gpg-agent` started inside a tree) would become IDE children, and the IDE would have to
  reap them. A `waitpid(-1)` reaper would steal exit statuses from `std::process::Child`
  handles held by other crates. It does not help after an IDE crash either (ADR 0211).

## Alternatives

### D1. Membership rule

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Group or session of the root, plus descendants by parent PID (to a fixed point), plus processes in a group or session led by such a descendant, plus tracked processes (PID and start time) still alive. Nothing is followed through `epmd`** | One `/proc` scan as before; selection is a few binary-search passes (µs) | One rule for stop, leak checks and priority; spec §1.3 holds for port programs | Watchers and Expert's engine node show up as the tree's processes | A daemon caught *while* daemonizing (between its two forks) is owned from then on |
| B. cgroup v2 per tree | Exact; `cgroup.kill` is atomic; +36 µs per spawn, plus 5.8 ms once for a delegated scope | Needs systemd, delegation and either a race or our own `clone3` spawn | Same | Linux only; a second implementation for macOS anyway |
| C. Subreaper on the IDE | Orphans stay findable | Tree attribution lost; zombie reaping across the whole IDE | — | Breaks other crates' `Child::wait` |
| D. Keep group/session only | — | — | Watchers invisible | Leaks (reproduced above) |

### D2. Identity across time

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Track escaped members by (PID, start time); on Linux also hold a pidfd for each and signal through it; `killpg` only for groups known to be ours (they hold a primary member, or their leader was just reached through its pidfd)** | One `pidfd_open` per escaped process, once (a handful per tree) | Same code on macOS minus the pidfd | — | macOS keeps a scan-to-`kill` window of microseconds |
| B. PID only | Cheapest | — | — | A reused PID could be signalled after hours |
| C. pidfd for every member | An fd and a syscall per process per scan | — | — | fd pressure on big trees |

### D3. Graceful order

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. SIGTERM to the primary members (group/session); escaped members get it as soon as no primary member is left (no extra wait); a forced stop sends SIGKILL to the primary members before the escaped ones** | A well-behaved port program exits on EOF and costs nothing extra | The BEAM shuts its ports down in its own order | No watcher-exit noise during shutdown; the VM is dead before `erl_child_setup` can die under it, so no `erl_crash.dump` | — |
| B. SIGTERM to everything at once | Same | — | Port programs die while the app is still draining; any helper that does act on SIGTERM dies under the VM | A future `erl_child_setup` that honours SIGTERM would make every stop write a crash dump |

### D4. When tracking happens

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. In the `&mut` paths that already scan (`stop` at its start, `wait`, priority changes, drop) and in a new `OwnedProcess::refresh_processes(&mut self)`; `live_processes(&self)` sees what was tracked but does not add** | No extra scans | API additive; `OwnedProcess` stays `Sync` | — | A port program orphaned between two scans that nobody made is missed by a later `live_processes` (a crash in the meantime is covered by ADR 0211's reaper, which scans when the IDE dies) |
| B. A background thread rescanning every N ms | ~2 ms CPU per scan with 520 processes, all the time | Threads in a synchronous crate | — | — |
| C. Interior mutability in `live_processes(&self)` | Same as A | `RefCell` makes `OwnedProcess` `!Sync`: API break | — | — |

### D5. Process-table scan (Linux)
`std::fs::read_dir("/proc")` allocates a name for every entry, and each `/proc/<pid>/stat`
path was formatted. The scan now reads `/proc` with `getdents64` and opens `<pid>/stat`
with `openat` relative to it, into stack buffers, and keeps names inline (no `String`
unless the process is a member). Parsing the extra start-time field is a hand-written
field skipper. In instruction counts (Callgrind, benchmark container) a leak check went
from 49,847 to 32,591 (−35%) and a stop of an exited tree from 72,378 to 43,528 (−40%).

## Decision
D1 A, D2 A, D3 A, D4 A, D5 as described. `priority_targets` is now the same member list, so
priority, stop and leak checks share one rule. `epmd` stays never owned; a process that
daemonized before ide-proc looked stays unowned ("detach by design", spec §1.3).

## Reasoning
1. **Performance.** No new scans: tracking piggybacks on the scans `stop`, `wait` and
   priority changes already made, and the scan itself got 35–40% cheaper in instructions.
   Spawning is untouched by this ADR (no per-spawn work). Wall clock, 5 interleaved rounds of
   300 jobs: `wait` 1,937 → 1,840 µs p50, `stop` of an exited tree 3,403 → 3,224 µs
   (`docs/perf/a-07-setsid.md`). cgroups would be the more exact Linux mechanism, but they
   add per-spawn cost and a systemd dependency, and macOS needs the ancestry code anyway.
2. **Developer experience.** One rule for all three uses, matching the spec's definition.
   The API change is additive (`refresh_processes`), and `live_processes` keeps its `&self`
   signature and `Sync`-ness.
3. **UI polish.** The run dock and leak checks list watchers and engine nodes as the tree's
   processes, and stopping a node writes no crash dump.

## Consequences
- `stop` of a tree with a port program that ignores SIGTERM now takes the full grace
  period and reports `Forced`, where it used to report `Graceful` and leak the program.
- `wait()` records `Exited` only once `erl_child_setup` and the port programs are gone too.
- Callers that poll for leaks should call `refresh_processes` (one scan, as before) so an
  orphan stays visible; `live_processes` is fine for one-off checks.
- A daemon started inside a tree that ide-proc happens to scan between its two forks is
  owned and will be stopped with the tree. Accepted: the window is microseconds, and `epmd`
  is excluded by name regardless.
- Tests: `setsid_child_is_owned_and_stopped`, `orphaned_port_program_ignoring_eof_is_stopped`,
  `daemonizing_grandchild_is_not_owned` (now a real double fork), unit tests in
  `sys/unix/list.rs`, and the Elixir-gated `port_program_ignoring_eof_is_stopped_with_its_node`.

## How to overrule
- Back to group/session only: make `list::select` stop after the first loop (no ancestry,
  no tracking). Stop and leak checks will miss port programs again.
- cgroups on Linux: add a backend behind `Tree::members`/`signal` that creates a cgroup per
  tree in a delegated scope and keeps this rule as the fallback.
