# 0410 — Terminal emulator core: alacritty_terminal 0.26 behind `ide-term`, vt100 retired

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06 (supersedes the vt100 choice of ADR 0341)

## Context
C-06 needs a real terminal: shells, full-screen programs (vim, htop, less), IEx, run
configurations. That means multiple tabs, resize with reflow, bounded scrollback with
visible truncation (G10), selection and copy, mouse reporting, and cheap redraws. ADR 0341
put a minimal vt100 screen behind Run in IEx as a stop-gap. The PTY itself (Unix openpty,
Windows ConPTY) is already ide-proc's (owned processes, the trust token, the crash reaper),
so the emulator only has to parse bytes and keep a grid. The licence rule excludes GPL code,
Zed's terminal crate among it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `alacritty_terminal` =0.26.0 (Apache-2.0), `default-features = false`; only `Term` and its `vte` processor are used, ide-proc keeps the PTY** | Parse 92–129 MB/s on our workloads (below); per-line damage tracking built in | Grid with reflow, selection (simple, word, line, block), scrollback ring, mode 2026 synchronized updates, OSC 52 policy, DSR/DA replies, 45 upstream ref tests (vttest, tmux, htop, vim) pass | Alacritty's correctness, which ConPTY output is already tuned against (Alacritty ships on Windows on ConPTY) | 0.x API churn (pinned with `=`); its tty module's dependencies come along unused (rustix-openpty, signal-hook, miow, windows-sys 0.59), all permissive and through `cargo deny` |
| B. Keep `vt100` 0.18 (MIT) | Parse 52–70 MB/s plain/colour/UTF-8, 107 MB/s on the htop capture | Small | — | No reflow, no selection model, no damage, no synchronized updates, no OSC 52: each would be ours to write |
| C. `vte` parser only, our own grid | As fast as we make it | Months of work: reflow, wide characters, scroll regions, selection, the modes | — | We would rediscover what alacritty's ref tests encode |
| D. `termwiz` / `wezterm-term` (MIT) | Comparable | The full emulator (`wezterm-term`) is not published on crates.io (git dependency on the WezTerm repository); larger tree | Excellent | Unpublished dependency, release cadence tied to WezTerm |
| E. Zed's `terminal` crate | — | — | — | GPL: excluded |

Throughput (release, 30 MB, 50×200 screen, median of 5 interleaved rounds, load ~6;
`cargo run --release -p ide-term --example throughput`):

| Workload | alacritty MB/s | vt100 MB/s | alacritty feed + snapshot per frame, MB/s |
|---|---:|---:|---:|
| plain text | 106.9 | 52.0 | 101.1 |
| SGR colour | 124.9 | 69.6 | 121.9 |
| UTF-8 mixed | 129.1 | 53.6 | 108.8 |
| htop capture (cursor moves) | 92.2 | 107.4 | 88.3 |

## Decision
Option A, in a new crate `ide-term` (no GPUI): `emu` (the `Term` wrapper: feed, replies,
title, clipboard, bell, snapshot), `session` (reader/writer threads on a PTY's two ends,
under a `FairMutex` so a flood cannot starve the UI), `keys` (xterm key, paste, mouse and
focus encoding), `shell` (ADR 0411) and `links` (ADR 0413). The CONSOLE's IEx run uses the
same `Session` and the same view as the TERMINAL tabs, so `runtime_ui::term` and the
vt100 dependency are gone from ide-ui (vt100 stays as an `ide-term` dev-dependency for the
throughput comparison only).

OSC 52 is `OnlyCopy`: programs may set the clipboard, never read it. Replies to queries
(DSR, DA, OSC 10/11 colour, window size) go back through the writer thread.

## Consequences
- 18 conformance tests on byte streams captured from real programs (vim, htop, less, IEx)
  and hand-written sequences (SGR, wide and combining characters, scroll regions, wrap,
  tabs, title, replies, cursor shapes, modes, synchronized updates, damage, scrollback
  truncation, selection, reflow, OSC 52).
- A future emulator swap stays inside `ide-term` (the view sees `Frame`, `Row`, `Run`).
- New transitive crates: rustix-openpty, signal-hook, miow, home, cursor-icon,
  windows-sys 0.59 (`cargo deny check` passes).
