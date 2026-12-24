# 1228 — Keys run in slices: a long macro lets input in and the window paint

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (review finding 6) · **Related:** ADRs 0670, 1195 (alternative C reconsidered)

## Context
`Editors::vim_run` stepped the engine until its queue was empty, in one go, inside one
GPUI update. ADR 1195 made Esc and Ctrl-C interrupt a replay, but in the app those keys
could not arrive until the run was over: the window was frozen for the whole run, up to the
200,000-step cap. On main, `20000@b` of a macro `A!` gave no reply to the driver's next key
within 90 s; `50000@a` of `jk` (about 100,000 steps) held the key typed meanwhile for about
a second.

ADR 1195 had rejected "run macros on a timer" because the pure engine (ADR 0670) would
become stateful across frames. It need not: the engine already holds its queue, so the
adapter can stop stepping and go on later without the engine knowing.

## Research
- Vim checks for typed keys during a long command (`ui_breakcheck`), so Ctrl-C interrupts;
  Neovim does the same from its event loop. VS Code's extension host runs a VSCodeVim macro
  as an async loop over the keys, so the window stays live.
- A GPUI frame at 60 Hz is 16.7 ms. One engine step of a motion is about 10 µs in the debug
  build (100,000 steps in about a second).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Run for a slice, then go on after a pause; the slice is at least 8 ms and as long as the pause before it, up to 100 ms** | a run longer than a slice takes up to twice its work time; a short run (most keys, a 1,000-step macro) is unchanged | Esc stops a runaway macro at once; the cap counts the whole run | the window paints during a long run | the run's state lives in the adapter between slices (two fields) |
| B. Fixed 8 ms slices | a 100,000-step run took 1.3–7.2 s against main's 1.0–1.4 s under load 14–40: each pause is a frame, which costs more on a loaded machine | as A | as A | — |
| C. Poll for Esc inside the loop | no pause | Esc only; no paint | frozen window | GPUI has no input poll inside an update |
| D. Run the engine on a background thread | a thread and a copy of the text per run | every effect must come back to the UI thread in order | — | the engine's effects touch the editor |

## Decision
**A**, in `vim_keys.rs`. Every 64 steps the run reads the clock. Past the slice it schedules
the rest (a 1 ms timer, then the run again if Vim is still in that editor), settles the
editor and returns. The resumed slice is as long as the pause was (8–100 ms), so on a loaded
machine the run gets at least half the time and a key typed meanwhile waits at most about
two pauses. The step count and the slice reset when the queue empties or the tab changes.

## Consequences
Paired runs of the `vim-mode` journey, debug driver builds of main 49924b6 and this branch,
llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating, three pairs with the final
code (1-minute load 14–41, other agents building). The driver polls at about 96 ms, so
times below that read as one poll.

| | main | branch |
|---|---|---|
| `500@a` of `jk` (1,000 steps): a key typed during it answered | 83–96 ms | 96–97 ms |
| `500@a`: the `x` typed after it landed | 274–458 ms | 275–476 ms |
| `50000@a` of `jk` (100,000 steps): a key typed during it answered | 958–1,070 ms | 85–120 ms |
| `50000@a`: the `x` typed after it landed (time to finish) | 1.32–1.47 s | 1.89–2.63 s |
| `20000@b` of `A!`, then Esc | no reply within 90 s | Esc answered in 199–347 ms; 63–159 of 20,000 appended |

Four earlier pairs with fixed 8 ms slices (alternative B) gave 1.25–7.20 s to finish the
100,000 steps (main 0.99–1.43 s), which is why the slice follows the pause.

- **Test:** the `vim-mode` journey's long-macro step fails on main ("no reply to type b
  within 90 s") and passes on the branch; it also fails when Esc does not stop the run
  ("Esc did not stop a running macro").
- A macro of edits is slow in itself (about 4–5 ms per `A!` in the debug build under load);
  that per-edit cost is listed as not done.
