# 0270 — Tests in the GUI: shared catalog, a driver thread per run, one redraw per frame; the TESTS navigator

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase D GUI, under spec §13.0 · **Tickets:** D-01 GUI (navigator, `ttw.s2` test tree), D-02 GUI ("event → rendered result p95 ≤ 250 ms on a 1,000-test run")

## Context
The Phase D core (ADRs 0251–0255) gives a `Catalog` (tree, stable identities, results, live
states), static discovery, and `TestJob`, whose `next_event` blocks until the next ExUnit
event. A 5,000-test run produces about 10,000 events in roughly a second. The GUI must show
the tree from source before any run and before trust, update it live without blocking input
(performance priority 1: no regression of `edit.input`, `ttw.s1`, `launch.cold`), and the
test tree is part of `ttw.s2` (tickets.md §3.2: "outline, symbol search, test tree").

## Research
- Per event the core costs ≈ 1.4 µs (decode, model, catalog; docs/perf/d-exunit.md); the
  expensive part is anything per event on the UI thread (a notify, a re-render, a tree copy).
- GPUI redraws a window at most once per frame however often `notify` is called, but each
  `notify` from a foreground task still costs an executor wake-up and entity update.
- GPUI's `uniform_list` (Apache-2.0) lays out only the visible rows; the navigator, the
  dock's output and the file tree already use it.
- Copying a snapshot of a 5,000-node catalog per frame is ~0.3 MB per frame of churn; locking
  for the visible rows' reads is tens of µs.
- Static discovery of all of hexpm's and its deps' test dirs (5,857 tests) takes 19 ms in the
  core (docs/perf/d-exunit.md); in the app it can start in `main()` with the other prefetches
  (session, highlight, project tree), before the window exists.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `Shared` (catalog + runs) behind a mutex; one driver thread per run folds up to 1,024 ready events per lock and wakes the UI through a `bounded(1)` channel; the UI pulls once per wake and draws once per frame from the visible rows** | UI work per frame is the visible rows, independent of the event rate; driver holds the lock ≈ 1.4 µs × burst | One state, one place to read; failure views read the parked job | Results stream at frame rate; no flicker | A long UI read under the lock delays the driver (bounded by visible rows) |
| B. Channel every event to the UI thread and fold there | 10k foreground wake-ups per run on the input thread | — | — | Typing stalls under a big run |
| C. Driver builds an immutable snapshot per burst for the UI | No lock on the UI side | — | — | Copies the whole tree per burst (allocation per event batch) |

## Decision
Option A.

- **State.** `exunit_ui::shared::Shared` = the `Catalog`, the `Discoverer`, the runs
  (`RunEntry`: phase, counts, bounded console tail of 256 KiB, the parked job for failure
  views) and a `generation` counter; `Arc<Mutex<_>>`, never held across a blocking call.
- **Drivers.** `exunit_ui::driver::spawn` starts one thread per `TestJob`: it blocks in
  `next_event` without the lock, then folds that event and every one already waiting (zero
  timeout, at most `BURST` = 1,024), releases, and `try_send`s on a `bounded(1)` wake channel
  (a busy UI is woken once however many bursts pass). It serves failure-view requests between
  events and parks the finished job.
- **UI.** `TestsService::pull` (one per wake) compares structure/results versions and emits
  `TestsEvent::Changed { structure }`; the navigator marks itself dirty and recomputes its rows
  (structure change) or only its aggregation (results change) once, in `render`; gutters are
  updated on the next frame (ADR 0271).
- **Navigator.** TESTS tab in the left navigator: apps → files → modules → describes → tests
  from `Catalog::tree`, `uniform_list` over the expanded rows; badges "from source" /
  "source + last run", per row origin labels (*runtime*, generated placeholders "names known
  after a run", "not reported", "outdated", "stale run"), never-run tests dimmed; a context
  menu (Run <test/describe/module/file>, Go to Source, Rerun All Failed) and header actions (Run All, Rerun Failed, Stop, the stale
  checkbox), disabled with the reason when untrusted or no toolchain.
- **Discovery on open.** `prefetch` starts `exunit_ui::discover` (files::detect + every test
  file) on its own thread in `main()`; `TestsService::open` takes it if ready (otherwise
  discovers off the UI thread), and the probed model rebuilds it only when its apps differ.
  `index.syntactic_ready` (`ttw.s2`) is marked when both the outline and the test tree are
  ready. Text only: works untrusted.

## Reasoning
1. **Performance.** Measured (release, Xvfb, uncapped frames, docs/perf/d-gui.md): a
   5,018-test generated suite (50 failures, ~10,000 events in ~1.1 s of `mix test`) streams
   with event → frame p50 3.0–4.5 ms, p95 7.8–11.4 ms, max 33 ms over 6 runs, navigator
   recompute p95 ≤ 1.4 ms, last result drawn 4–14 ms after `mix test` exits; the spec's
   250 ms (D-02, 1,000 tests) is met at 5× the size. `ttw.s2.cold` on `library` 97.7–99.0 ms (base
   99.9–101.9), `ttw.s1.cold` 105.9–106.2 ms (base 109.2–112.0), `launch.cold` unchanged;
   hexpm (5,610 tests, 315 files) discovered in 20–136 ms, inside its ttw.s2 (≈ 0.9–2.2 s,
   same as before).
2. **Developer experience.** The tree is there before trust and before any run, with the
   origin of each entry said; one state backs the navigator, gutter, status item, dock and
   failure panel, so they never disagree.
3. **UI polish.** Results appear at frame rate without layout jumps (row heights fixed);
   collapsed state and selection survive re-discovery (identities are stable).

## Consequences
- One OS thread per running test job (at most a few: runs are serialised per build root).
- Views must keep their lock scope to the rows they draw; a new view that needs the whole
  tree should compute once per change, as the navigator's aggregation does.

## How to overrule
Replace `driver::fold` with a per-event channel (option B) or snapshotting (option C); the
views only depend on `Shared` and `TestsEvent::Changed`.
