# 1171 — The whole-IDE soak's runs, what they found, and the budgets proposed for ptys, watches and children by kind

**Status:** accepted (the budgets: proposed, for the lead; `perf/budgets.toml` and `fixtures/manifest.toml` are protected) · Lead note (2026-12-24): the three proposed budgets are applied to `perf/budgets.toml` and `fixtures/manifest.toml` (51 budgets).
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch P, under spec §13.0 · **Tickets:** hardening P (ZED-15) · **Related:** ADRs 0192, 0625, 1060, 1084, 1158, 1170, 1172, 1173

## Context
ADR 1170 made the soak run the whole IDE and judge ptys, watches and children by kind. The
brief for batch P asked for a 30-minute run on main's binary to prove the workload, then
a 2-hour run, with every slope reported beside the load, and a fix for each leak that is
Iridis's.

All runs: debug build with `--features driver`, `iridis-linux-run:spike`, each IDE on its
own Xvfb 1440 × 900 with no window manager, `HEX_OFFLINE=1`, a fresh work folder. "Main's
binary" is main a9933cb with only the soak's probe and driver additions (ADR 1170).

## The runs

| Run | Binary | Load (1 min) | Length | Result |
|---|---|---|---|---|
| Trial, all areas | main + probe | 2.9 | 14 min, 4 cycles | Workload ran. Slopes failed on a run too short for its 6-minute first cycle (below) |
| 30 minutes, all areas | main + probe | 6–18 | stopped at 14 min, cycle 5 | **The long-lived shell was gone**: Refresh Project (every fifth cycle) had ended it. A harness expectation, fixed in the harness; the behaviour is recorded below |
| 30 minutes, all areas | main + probe | 7–16 | stopped at 23 min, cycle 7 | **Stage All failed**: "fatal: pathspec 'lib/hexpm/accounts/soak_teams.ex' did not match any files". Fixed (ADR 1173). This run's main IDE also had no Expert engine for cycles 1–4 (below) |
| 15 + 15 minutes, `groups,git,bulk`, paired | main + probe, then branch | 7–16, then 16–3 | 8 and 9 cycles | Both passed; ~33 MiB less at cycle ends with ADR 1172 |
| **2 hours, all areas** (`--hours 2 --keep`) | branch | 4.0 at start, 10–42 during (other work on the host: builds, tests), 25.8 at the end | 7,230 s, 37 cycles | **Passed**, both IDEs |

### The 2-hour run

Warm-up 1,440 s; 241 samples per IDE; each area ran 37 times (30 after the warm-up). The
host swapped during the second hour (5.7 GB of swap in use at the end, from other work),
so RSS and anonymous memory fell when pages went to swap: the live heap is the series to
read there.

| After the warm-up | Main IDE (`phoenix-with-deps`) | Lab IDE (`library`) | Threshold |
|---|---:|---:|---:|
| RSS slope | −44.7 MiB/h | −43.9 MiB/h | 64 |
| Anonymous RSS slope | −21.1 MiB/h | −19.1 MiB/h | 64 |
| Live heap slope (informational) | +0.8 MiB/h | +0.8 MiB/h | — |
| Live heap at idle, first → last hour | 142 → 140 → 141 MiB | 76 → 77 → 77 MiB | — |
| Open handles slope | −0.4/h | −0.3/h | 30 |
| Threads slope | −0.3/h | −0.3/h | 10 |
| inotify watches at cycle ends | 205, slope 0.0/h | 8, slope 0.0/h | 30 |
| pty handles at cycle ends | 3, slope 0.0/h | 2 (the last IEx session's), slope 0.0/h | 4 |
| Descendants at cycle ends: all, shells, BEAMs, Expert | 9, 1, 2, 5 at every end | 8, 0, 2, 5 at every end | +2, +1 each |
| X server RSS slope (informational) | −1.9 MiB/h | −2.6 MiB/h | — |
| Second half: RSS, anonymous, handles, threads | −67.8 MiB/h, −44.0 MiB/h, −0.7/h, −0.4/h | −86.0 MiB/h, −57.2 MiB/h, −0.8/h, −0.9/h | — |

Per area after the warm-up (mean change over one pass; memory moves within a cycle and
returns by its end):

| Area | Mean time | Δ anonymous | Δ handles | Δ ptys | Δ threads | Δ children |
|---|---:|---:|---:|---:|---:|---:|
| editor | 11 s | +41.1 MiB | −0.3 | −0.6 | +0.3 | −1.0 |
| terminal | 9 s | +1.7 MiB | +0.1 | +0.6 | −0.4 | +0.8 |
| vim | 9 s | −40.7 MiB | 0 | 0 | 0 | +0.2 |
| groups | 55 s | +10.3 MiB | 0 | 0 | 0 | 0 |
| generate | 20 s | +12.6 MiB | 0 | 0 | +0.2 | 0 |
| git | 28 s | +15.6 MiB | 0 | 0 | 0 | 0 |
| bulk | 17 s | −1.2 MiB | 0 | 0 | 0 | 0 |
| debugger (lab) | 9 s | +1.3 MiB | 0 | 0 | 0 | 0 |
| runtime (lab) | 7 s | +0.6 MiB | −2.0 | −2.0 | 0 | 0 |
| iex (lab) | 6 s | −0.8 MiB | +2.0 | +2.0 | 0 | 0 |

The editor area's +41 MiB is its test run, given back by ADR 0625's trim 15 s later
(during the vim area: −40.7 MiB). The runtime and iex areas trade the console's terminal
(finding 5). No thread name grew after the warm-up. No leak was found; the report, the
samples and the per-area and cycle-end readings are kept for the lead.

## What the runs found

1. **Stage All refused everything when one listed file had gone** (Iridis; fixed, ADR
   1173).
2. **Free pages kept after tabs close and files reload** (Iridis's allocator policy; fixed,
   ADR 1172). Not a leak: the live heap was flat.
3. **Refresh Project ends the terminals' shells and stops a running app** (Iridis, by
   design: ADRs 0192 and 1084 define Refresh Project as reopening the folder). The soak's
   long-lived shell died at the fifth cycle's refresh, without a question. A user who runs
   Refresh Project to rescan the tree loses their shells and their `iex -S mix` session.
   Not changed in the hardening window: keeping shells and the run across a reopen needs
   the reopen to keep the terminal panel, its link roots and the runtime slot, which is a
   behaviour change. Listed under "Not done" in the progress log, with the suggestion that
   Refresh Project asks first when shells or a run are live, or rescans without reopening.
4. **Two Experts starting together on one cache folder race** (upstream, Expert 0.2.6).
   Both IDEs' Experts built their engine in `~/.cache/expert/0.2.6/elixir-1.20.5-erts-17.1.3/`
   at once; the main IDE's build failed with "could not read file stats
   …/consolidated/Elixir.Enumerable.beam: no such file or directory". Its status bar still
   said "Expert: ready", and Expert ran without its engine (one process instead of five)
   until the fifth cycle's Refresh Project restarted it. The soak's per-kind check caught
   it ("Expert at a cycle's end grew from 1 to 5"). A user meets it with two Iridis windows
   opened at once, or Iridis and another editor using Expert, when the engine is built. The soak's
   lab now has its own `XDG_CACHE_HOME` (ADR 1170). Worth filing upstream: take a lock
   around `build_engine.exs`, or build into a temporary folder and rename.
5. **The console keeps the last IEx session's pty after Stop App** (Iridis, by design).
   The lab held 2 pty handles from each IEx run until the next run replaced the console's
   terminal: bounded at one session, so the scrollback stays readable after the VM ends.
6. **The debugger's and the readable output's threads** (`iridis-debug`, `iridis-debug-wa`,
   `iridis-readable`) appear with the first session and stay at one set; the thread count at
   every cycle end was the same from cycle 2 on.
7. **A slope on a run whose first cycle is most of the warm-up says little.** The 14-minute
   trial's warm-up (20 %, 2.8 minutes) ended inside its 6-minute first cycle (Expert's
   first build, the first test compile), so its slopes (main 440.7 MiB/h, lab 69.4 MiB/h
   RSS) were the first cycle's caches filling: the cycle-end readings were flat
   (main anonymous 229 → 276 → 279 → 283 MiB; ptys, watches, threads and children
   unchanged). Use 30 minutes or more.

## Proposed budgets
The thresholds ADR 1170 judges are in `xtask/src/journeys/soak.rs` (`THRESHOLDS`). To
make them budgets like ADR 0625's, add to `perf/budgets.toml` after `soak.anon_slope`:

```toml
[[budget]]
metric = "soak.watches_slope"
fixture = "phoenix-with-deps"
os = "linux"
unit = "count"
threshold = 30.0
note = "inotify watches growth per hour at cycle ends after the warm-up (least squares), both soak IDEs (the lab on a copy of library), Linux only; cargo xtask soak (ADR 1170)"

[[budget]]
metric = "soak.pty_slope"
fixture = "phoenix-with-deps"
os = "linux"
unit = "count"
threshold = 4.0
note = "pty handles growth per hour at cycle ends after the warm-up (least squares), both soak IDEs, Linux only (ADR 1170)"

[[budget]]
metric = "soak.extra_of_a_kind"
fixture = "phoenix-with-deps"
unit = "count"
threshold = 1.0
note = "shells, BEAMs (not Expert) and Expert at a cycle's end, each above its count at the first cycle end after the warm-up, both soak IDEs (ADR 1170)"
```

and to `phoenix-with-deps`'s `budgets` list in `fixtures/manifest.toml`:
`"soak.watches_slope", "soak.pty_slope", "soak.extra_of_a_kind"`. That makes 51 budgets.

Why these numbers:

- **Watches, 30/h:** the main IDE watches 205 folders of `phoenix-with-deps` and the lab
  8, flat in every run. A leak of one watch per cycle (20/h at 3-minute cycles) is below
  it, but the watch limit is per user and large (since Linux 5.11 the default
  `fs.inotify.max_user_watches` scales with memory; this host allows 243,468); 30/h would
  take years to reach it.
  The point of the budget is a regression that re-watches the tree (hundreds an hour).
- **ptys, 4/h:** every cycle opens and closes three terminal tabs and an IEx session. One
  pty left per cycle is 20/h and fails. The cycle ends were flat in every run.
- **Children of a kind, +1:** ADR 0625's +2 on the total lets a leaked BEAM hide behind an
  Expert process that ended. Per kind, one extra allows a process caught mid-exit.

The RSS, anonymous, handle and thread budgets of ADR 0625 and 1060 are unchanged: the 2-hour run passed them by a wide margin with ten areas, so there is no case for loosening them, and too little history for tightening them.

## Consequences
- The soak's coverage list in ADR 1158 is down to a watch limit reached during a soak, and
  sleep and wake.
- Upstream, worth filing (not filed): Expert's concurrent engine builds (finding 4); GPUI's
  X11 refresh loop (ADR 1158, unchanged).
