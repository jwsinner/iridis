# 1170 — The soak runs the whole IDE: areas, a lab IDE, driver commands, and what can leak judged by kind

**Status:** accepted (the new budgets: proposed, for the lead; see ADR 1171)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch P, under spec §13.0 · **Tickets:** hardening P (ZED-15) · **Related:** ADRs 0622, 0625, 1060, 1061, 1158, 1171

## Context
ADR 1158 listed what the soak (ADR 0625) did not exercise: terminals, Vim mode, editor
groups and many tabs, the debugger, the runtime views and IEx, generators, refactorings,
the diff and blame views, git operations, and bulk external changes. It also judged only
RSS, anonymous RSS, open handles, threads and the number of descendants. A leak of ptys,
inotify watches or BEAMs of one kind, offset by another kind settling, would pass.

ZED-15 (memory growth over days of use) names the causes Zed's issues found: queues filling
while the main thread stalls, allocations per composition frame, and buffers per terminal
event (a terminal flooded with bells).

## Research
- **What other IDEs run.** VS Code's smoke tests (`test/smoke`) drive Electron through
  Playwright: one pass over each area, not a soak, and no resource judgement. IntelliJ's
  performance plugin replays scripts (`%openFile`, `%delayType`) and reports memory per
  script. Chromium's memory-infra is the closest model for attribution by allocator
  (ADR 1060). None of them judges ptys, watches or child processes by kind.
- **hex.pm and a database.** `phoenix-with-deps`'s `test` alias runs `ecto.create`, its
  app needs PostgreSQL to start, and its dev server's watchers install esbuild and
  Tailwind from the network. PostgreSQL in a container was looked at: the run image has
  no `psql` for `ecto.load`, and a second container per soak adds a moving part to every
  run. So the debugger, runtime and IEx areas need a project that runs offline with no
  database.
- **`library`** (a fixture: an OTP application with a supervision tree and ExUnit tests)
  runs offline once its dev-only dependencies are removed. The journey probe and driver
  follow one window per process, so a second project means a second IDE.
- **Linux readings, all from outside the process:**
  - `/proc/<pid>/fd` links name each handle's kind: `/dev/pts/*` and `/dev/ptmx` (ptys),
    `pipe:`, `socket:`, `anon_inode:inotify`, `/dev/dri/*` (GPU), other `anon_inode:`.
  - `/proc/<pid>/fdinfo/<fd>` of an inotify fd has one `inotify wd:` line per watch.
  - `/proc/<pid>/task/*/comm` names each thread; trailing digits are folded so
    Mesa's 16 `llvmpipe-N` threads count as one name, `llvmpipe-#`.
  - GPU resources: under Xvfb, GPUI's Vulkan renderer runs on Mesa's software driver
    inside the Iridis process (its `llvmpipe-N` threads are Iridis's), so textures, glyph
    atlases and buffers count in Iridis's own anonymous memory (smaps' "other
    anonymous"), and `/dev/dri` handles show any real device. What Iridis hands the X
    server (windows, presented images, shared-memory segments) is the X server's memory.
    Each IDE has its own Xvfb, so that reading is the IDE's alone. A real GPU's memory is
    not visible from `/proc`; that stays a founder check.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Areas run in turn each cycle, each selectable (`--only`, `--skip`); a second "lab" IDE on a scratch `library` for the debugger, runtime and IEx; readings by kind around each area and at each cycle's end** | none in the app: the readings are outside it; the driver commands exist only with `--features driver` | a leak is attributed to an area; one area can be soaked alone | none | two IDEs double the soak's memory (~1.2 GB); the lab adds a second Xvfb |
| B. One IDE; hex.pm with PostgreSQL in a second container | none | one IDE | none | `psql` missing in the image; a network and a container per run; hex.pm's dev server still wants the network |
| C. One IDE; switch folders each cycle between hex.pm and `library` | none | one IDE | none | the switch itself (index, Expert restart) dominates the cycle and hides leaks of either area |
| D. Separate soaks per area | none | simple | none | areas that leak together (a branch switch with many files open) never meet |

For the commands the GUI cannot reach reliably through gpui-kit's driver:

| Option | Performance | Developer experience | Other risks |
|---|---|---|---|
| **Three driver-only commands, through a `<state>.cmd` file the probe loop takes by rename: `debug-test-at-cursor`, `close-terminal <id>`, `close-view`** | none in release builds (`cfg(feature = "driver")`) | each one replaces a gutter click by coordinates, or a tab's close button that only shows on hover | they bypass the click itself, so a broken button is not caught here (the journeys click them) |
| Coordinates from `frame` | none | brittle across layouts | a missed click fails the soak at hour two |

## Decision
- **A.** `xtask/src/journeys/soak_areas.rs` holds the areas, in cycle order: `editor`
  (ADR 0625's cycle), `terminal`, `vim`, `groups`, `generate`, `git`, `bulk` in the main
  IDE; `debugger`, `runtime`, `iex` in the lab. What each does is in
  `docs/testing/journeys-and-soak.md`. Every check an area makes is a user-visible
  result (the disk equals the buffer, the file a command wrote, no tab dirty after a branch
  switch, the generated file gone after Undo), and an area that fails fails the run.
- **The lab IDE** opens a copy of `library` with `defp deps, do: []` and one more test
  (`test/soak_debug_test.exs`), trusted, offline (`HEX_OFFLINE=1`), on its own Xvfb (two
  windows on one X screen with no window manager take each other's focus).
- **The terminal area** rings 200,000 bells in one tab and prints 2.7 MB in another
  (ZED-15's bell flood; Iridis keeps the bell as one flag, so it cannot queue).
- **Driver commands** (`crates/ide-ui/src/workspace_journey.rs`, `journey.rs`): the
  harness writes `<state>.cmd` by rename; the probe loop renames it to `.cmd.taken`,
  deletes it and runs each line on the UI thread. The probe's `driver_cmds` reports how
  many ran and the last error, so the harness knows a command ran and failed loudly
  otherwise.
- **New probe fields:** `terminal` (tabs with id, kind and exited; the active tab; focus),
  `console_term_focused`, and `debug` (state, breakpoints, paused threads, the execution
  point, the test run).
- **Readings** (`xtask/src/journeys/resources.rs`): handles by kind, inotify watches,
  threads by name, descendants by kind (shell, Expert, other BEAM, git, other), and the X
  server's RSS. Every 30 s into `samples.csv` and `samples-lab.csv`; before and after each
  area (after a 15 s grace for children to be reaped) into `areas.csv`; after 20 s idle at
  each cycle's end into `cycles.csv`.
- **Judged, both IDEs, after the warm-up:** ADR 0625's and 1060's slopes on the 30 s
  samples; inotify watches ≤ 30/h and pty handles ≤ 4/h (Linux) on the cycle-end readings;
  shells, BEAMs and Expert at each cycle's end, each at most one above its count at the
  first cycle end after the warm-up. The descendant total keeps ADR 0625's +2.
- **Why ptys at cycle ends.** A terminal pass holds four ptys for its tabs while it runs.
  In a 7-minute trial, one sample out of 16 landed in a pass and made the pty slope
  23.7/h while every cycle end had the long shell's 3. The cycle ends come after 20 s idle
  at the same point of every cycle. A run with fewer than 3 cycle ends after the warm-up
  falls back to the samples.
- **The lab has its own cache folder** (`XDG_CACHE_HOME`). With one shared
  `~/.cache/expert`, the two Experts built their engine at the same moment and one build
  failed (ADR 1171).
- **Informational:** each area's mean change per pass and the slopes after it; the second
  half's slopes; the threads whose names grew; the X server's RSS (Xvfb's own pools make it
  noisy, so it is not judged until a few runs show its spread).

## Consequences
- The soak's coverage list in ADR 1158 now has two items left: a watch limit reached during
  a soak, and sleep and wake. Neither can be produced in the run container without
  changing system settings.
- A cycle takes about 3 minutes instead of 1, so a 2-hour run has ~40 cycles of each area
  rather than ~120 of the editor alone.
- The soak needs ~1.2 GB more memory for the lab IDE and its BEAMs. Skip the lab areas
  (`--skip debugger,runtime,iex`) where that matters.
- **Tests:** `soak_areas::tests::areas_are_selected_by_only_and_skip_in_cycle_order`;
  `soak::tests::watches_and_ptys_that_settle_pass_and_a_steady_leak_fails`,
  `ptys_and_watches_are_judged_at_cycle_ends_where_they_are_given`,
  `children_of_a_kind_must_come_back_at_each_cycle_end`,
  `grown_thread_names_are_listed_largest_first`; `resources::tests::handles_are_counted_by_what_they_point_at`,
  `watches_are_the_wd_lines_of_fdinfo`, `pool_threads_fold_and_children_sort_by_kind`. The runs themselves are in ADR 1171.
- **macOS:** the readings by kind are Linux-only (`None` elsewhere); RSS, handles and
  threads come from `ps` and `lsof` as before. **Windows:** the soak still exits with a
  message.
