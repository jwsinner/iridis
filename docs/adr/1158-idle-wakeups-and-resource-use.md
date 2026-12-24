# 1158 — Idle: ide-fs's debounce thread blocks instead of polling; whole-app wakeups measured; typing latency and the soak's coverage

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (ZED-22, ZED-31, ZED-15) · **Related:** ADRs 0153, 0625, 1150

## Context
ZED-22: editors that wake the CPU while nothing happens drain batteries and keep laptops
from sleeping. `ide-fs`'s debounce thread waited with `recv_timeout(100 ms)` even with
nothing pending: 10 wakeups a second for the life of every open project.

## Decision
- The debounce loop blocks on `recv()` when nothing is pending, and uses `recv_timeout` only
  until the next batch is due. The notify handler sends a `Wake` after an overflow, and
  `Drop` sends one so the thread ends at once.
- No other polling was found in Iridis's own idle threads. `ide-proc`'s `Backoff` (1 to
  32 ms) runs only inside bounded waits for a process to exit, never while idle.

## Measurements
Release builds of main c14d264 and the branch, `iridis-linux-run:spike`, Xvfb 1440 × 900
with no window manager, `phoenix-with-deps` open (untrusted, so no Expert or Mix), a fresh
data folder. After a 25 s settle, each thread's context switches (voluntary and
involuntary, from `/proc/<pid>/task/*/status`), the process's CPU ticks and `/proc/<pid>/io`
were read over 20 s. Three pairs, alternating, at a load of 10–24 from other work on the
host.

| Over 20 s idle | main | branch |
|---|---:|---:|
| Wakeups, all threads (per second) | 92.0, 91.8, 90.0 | 69.8, 70.1, 71.9 |
| — the UI thread | 1,277, 1,273, 1,277 | 1,276, 1,279, 1,278 |
| — `ide-fs-watch` (debounce) | 401, 402, 402 | 0, 0, 0 |
| — `Timer`, `Worker`, `blocking` (2 Hz each, which fits a 500 ms caret blink) | 40–81 each | 40–80 each |
| CPU ticks (1/100 s) | 5, 7, 10 | 3, 9, 8 |
| Bytes written to disk | 0, 0, 0 | 0, 0, 0 |

- **What is left is GPUI's.** On X11, `gpui_platform_linux` runs a refresh timer at the
  display's rate (`start_refresh_loop`) for as long as a window is visible. It wakes the UI
  thread about 60 times a second even when nothing is dirty. Iridis cannot stop it without
  a fork. Worth filing upstream: stop the refresh loop while nothing is invalidated, and
  restart it on the next `refresh`. Wayland uses frame callbacks, and macOS's behaviour is
  a founder check (`pmset`, Activity Monitor's Energy tab).
- **Disk:** nothing is written while idle. The session is written only after a change,
  throttled to once a second (ADR 0323).

## Typing latency (ZED-31)
`edit.input`, 10k lines, 200 keystrokes, the same builds, paired and alternating at a load
of 9–15. `input_work_frames_p95`: main 0.39, 0.42, 0.26; branch 0.21, 0.19, 0.42. The
spread is the host's load. Nothing in this batch touches the keystroke path; no regression.

## The soak's coverage (ZED-15)
The soak (ADR 0625) edits, saves and undoes in a rotating file, runs and cancels tests,
searches, goes to files and reloads the project, for hours, with Expert running. It judges
the growth of memory, anonymous memory, handles, threads and child processes. It does
**not** exercise the items below. *Batch P (ADRs 1170–1173) made the soak run the whole
IDE; each item says what covers it now.*
- terminals (long-lived shells, output floods, many tabs): **covered**, the `terminal`
  area (a long-lived shell, three tabs a cycle, 2.7 MB of output and 200,000 bells);
- Vim mode, editor groups, many tabs opened and closed: **covered**, the `vim` and
  `groups` areas (30 files a cycle across three groups);
- the debugger, the runtime views and the supervision graph, and IEx sessions:
  **covered**, the lab IDE's `debugger`, `runtime` and `iex` areas;
- generators, refactorings and the diff and blame views: **covered**, the `generate`
  area;
- git operations (stage, commit, branch switches that rewrite many open files):
  **covered**, the `git` area (40 files rewritten by a branch switch with 10 open);
- external changes in bulk (`git checkout` of another branch, `mix format` of the tree):
  **covered**, the `bulk` area (40 files rewritten from outside, then restored);
- a watch limit reached, and sleep and wake: **still not covered**. Reaching the limit
  means changing `fs.inotify.max_user_watches`, a system setting, and the run container
  cannot sleep. ADR 1150's tests cover the limit; sleep and wake is a founder check.

These are the places to look first if memory grows over days. The soak now also judges
ptys, inotify watches, and shells, BEAMs and Expert apiece (ADR 1170).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Block when nothing is pending** | 10 fewer wakeups a second | — | — | A missed wake would delay a batch: covered by `Wake` on overflow and on drop |
| B. A longer poll (1 s) | Fewer wakeups, still some | — | — | Still polls |

## Consequences
- **Test:** `ide-fs/tests/idle.rs::an_idle_workspace_does_not_wake_up` (main: "ide-fs threads
  woke 20 times in 2 s of idle"; the branch: at most 3, and drop under 1 s).
