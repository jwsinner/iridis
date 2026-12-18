# 0340 — The runtime workspace in the window: one run per window, a ticker on the UI thread, every helper call on a worker, models swapped by pointer

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** E-01–E-05 GUI (`crates/ide-runtime/README.md`, GUI checklist steps 1–7)

## Context
Phase E's core (`ide-runtime::helper`, ADRs 0290–0299) gives the GUI a `RuntimeRun`
(launch, `poll()`, `status()`, Stop, Detach), a `RuntimeClient` whose requests return a
`PendingReply`, and models (`SupervisionTree`, `ProcessTable`, `NodeTable`) refreshed by
functions that block until the VM answers. The GUI must keep the UI thread cheap per frame
(perf > devx > polish), never poll the process table by itself (spec §8.8.2), never log or
persist a state snapshot, and run nothing in an untrusted folder (G9).

Things measured or checked first:
- `RuntimeRun::poll()` reads a channel and the process state; `status()` copies a few
  strings. Both are microseconds. `RuntimeSession::nodes()`, `stop()` and `detach()` wait
  for the VM: milliseconds to seconds.
- `PendingReply::wait()` decodes on the waiting thread. A process table of 2,000 rows
  decodes in about 1 ms, and a large state snapshot takes longer.
- The helper is loaded before the project's applications start (`-eval` on boot). A tree
  refresh made right at attach (first try in this lane) listed only `kernel` and `stdlib`.
- The models are `Clone`, and the core's `refresh_tree` and `refresh_processes` take
  `&mut` models.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One `RuntimeService` entity per window. A ticker on the UI thread (50 ms while starting, 250 ms after, stopped when no VM runs) calls `poll()`, `status()` and `note_output`. Every request runs on a background-executor thread, which clones the model's `Arc`, refreshes the clone and hands it back to be swapped in. Stop, Detach and `nodes()` move the `RuntimeRun` to a worker and back** | UI thread: a channel read every 250 ms and one pointer swap per answer. Views draw the previous model until the swap | One owner of the run; models are plain data, tested without a VM | Views never wait, and show "Loading…" only for the first answer | A clone per refresh: for 2,000 rows about 100 KB, well under 1 ms |
| B. A dedicated runtime thread owns the run and the models; the UI gets snapshots over a channel | Same per-frame cost; one more thread | A second state machine and message protocol between thread and UI | Same | Two copies of the state to keep consistent |
| C. Call the core on the UI thread | Stalls frames for the VM's round trip (5–50 ms, seconds for Stop) | Simplest | Jank | Violates the brief |
| D. Poll from the views' render | Ties polling to frame rate | — | — | Polls while hidden or not at all |

## Decision
Option A, in `crates/ide-ui/src/runtime_ui/mod.rs` (`RuntimeService`), with the workspace
glue in `workspace_runtime.rs`:

- **One run per window.** A second Run while one is alive says "already running: stop it
  first". Opening another folder or revoking trust stops the run (`runtime_shutdown`).
  Quitting the app stops it with a 300 ms grace period (`on_app_quit`).
- **Trust.** Runs start only with the `TrustedProject` token and toolchain from
  `ProjectServices::mix_context()`. An untrusted folder has neither: the Run commands are
  disabled with the trust reason in the palette and in the RUNTIME view, next to a "Trust
  Folder…" button.
- **Helper install.** `HelperDist::install` runs once, on the first Run, on a worker.
  Startup never pays for it.
- **The build root while the VM boots.** `mix run` and `iex -S mix` compile the project
  first. Started straight through the supervisor, the first perf-e2e runs counted 4
  `compile.redundant` events, because `scan_audit` saw a compile the queue did not know.
  A Run therefore reserves the build root (`JobQueue::reserve`, the pattern ide-exunit
  uses): it waits behind another compile of the same project and `MIX_ENV` (up to 10
  min), `attach_run`s the VM's run id, and `finish`es the reservation when the run leaves
  `Starting` (attached, uninstrumented or exited). Holding it for the app's whole life
  would block every Mix: Compile while a server runs. The queue's record therefore covers
  the boot, and the RUN dock lists it as a finished job. Mix's own build lock still
  guards later compiles.
- **The first look waits for the project's application.** After attach a worker asks
  APPLICATIONS with backoff (50 ms doubling to 1 s, at most 20 s) until `app:` from
  `mix.exs` is running. The tree shows "Waiting for :otp_lab to start…" until then. Then
  the tree loads (applications and the top supervisors' children) along with the node list.
  The process table loads only when the user opens PROCESSES or presses Refresh.
- **Refresh** (button, palette "Runtime: Refresh") refreshes the tree as expanded
  (`ExpandPolicy::AsMarked`), plus the process table if it was ever loaded, plus the node
  list. Expanding or collapsing a row queues a tree job. Jobs run one at a time and later
  ones coalesce. The tree and table parts of one Refresh form a group: each model is
  swapped in when it arrives, and the view is notified once, when the last one is in.
  That gives one redraw, and a frame drawing the first part cannot delay applying the
  second (ADR 0346 measured this).
- **Node events.** `poll()` applies node events to the session's `NodeTable`, so each
  tick copies the table only when its fingerprint (names, generations, connection flags)
  changed.

## Consequences
- The UI thread never waits on the VM. Measured on the 10,000-worker lab VM in
  docs/perf/e-gui.md.
- Requests are serialized per model, not per session: a tree refresh and a process refresh
  may run at once on two workers. The client multiplexes them on one connection.
- The waiting step adds one APPLICATIONS round trip (under 1 ms) to every attach. For a
  project whose application never starts, the first look comes after 20 s with what is
  there.
