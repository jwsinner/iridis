# 0343 — The RUNTIME view replaces the editor area: header, three tabs (supervision, processes, nodes), details and state inspector on the right

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** RT-01, E-02, E-03, E-05 GUI

## Context
The runtime workspace needs room: a supervision tree that may be deep, a process table
with six columns, a node table, and the state inspector next to whichever process is
selected. The editor area already hosts aux views (diffs, package pages; ADR 0321) that
replace the editors until closed. The navigator column is 180 px wide, too narrow for a
tree with PIDs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. An aux view in the editor area (ADR 0321 pattern): RT-01 header; SUPERVISION / PROCESSES / NODES tabs; a 400 px right column with the selected process's details and the inspector. Escape closes it** | Lists are `uniform_list`s; rows built only for the visible range; tree rows flattened on the worker with each update | Reuses `Aux` plumbing and focus handling | Full width for the tree and table; the inspector beside the selection | Hides the editor while open (Open Source closes it and opens the file) |
| B. A navigator tab (left) for the tree, a bottom tab for processes | — | Three places to keep in sync | Cramped tree; processes squeezed under the editor | — |
| C. A separate window | — | Window management, its own focus/keys | Good for two screens | GPUI multi-window and session restore work |

## Decision
Option A (`runtime_ui/view.rs`, palette "Show Runtime" or the Runtime button in the
CONSOLE).

- **Header (RT-01):** a status dot coloured by `Connection`, the command, the state,
  node name or "distribution disabled", OTP / ERTS / Elixir versions, uptime, VM pid and
  run number. A tooltip shows session, run id and root pid. Refresh, Console, Detach,
  Stop and close buttons.
- **Banners:** why the run is uninstrumented (`helper_diagnostic` included), detached,
  what is left after Stop (`remaining`, when not empty), and Stop errors.
- **SUPERVISION:** applications, then their top supervisors, indented. Arrows on
  supervisors (`is_supervisor`); a click near the arrow or a double click expands or
  collapses. Marker rows show Loading, "… N more", "N children: confirm to list" (scale
  guard; Confirm re-plans with `confirm`) and failed expansions. Restarting, not running
  and exited children are shown, and a "↻ n" badge carries a tooltip with the previous
  PID. Rows changed by the last refresh are tinted. A footer gives the refresh's time and
  statistics.
- **PROCESSES:** Name, PID, Current function (a link to the source), Memory, Mailbox and
  Reductions. Name and current function share the width, the numeric columns are fixed.
  Search goes through `ProcessTable::search` into a reused index vector. "N of M processes
  shown (limit 2,000…)". The table loads on first open and on Refresh, never on a timer.
- **NODES:** this VM's node or "distribution disabled (unnamed node…)". Peers show
  visible or hidden, connected, first seen, last change and generation. Their metrics read
  "not sampled", and a tooltip gives the nodedown reason. Refresh nodes uses `nodes()` on
  a worker.
- **Right column:** the selected process (state, restarts, status, initial call, memory,
  mailbox, reductions, links and monitors, behaviour), Inspect State and Open Source; under
  it the inspector (ADR 0344).

Driver note: the gpui-kit driver finds elements only through accessibility labels. These
views are plain `div`s, so the scripted screenshots click by coordinates.

## Consequences
- The view holds no copy of the models. It reads the service's `Arc`s each frame and
  draws only the visible rows.
- Screenshots in docs/demo/img/runtime-*.png.
